//! The agent's side of a restore: it lists the archives of a volume, serves an encrypted archive
//! and restores a volume from the plain archive in the body of a request.
//!
//! The agent never sees an age identity. The plain archive is spooled to a file in the stack's
//! backup folder that only the agent can read, which is deleted whatever happens. A restore holds
//! the same turn as a reconcile and a backup, so nothing else touches the stack while it runs, and
//! it runs to its end in a task of its own when the caller hangs up.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aegis_api::version_1::{
    ARCHIVE_PATH, ARCHIVES_PATH, ArchiveListing, DEFAULT_WAIT_SECONDS, MAX_WAIT_SECONDS, Occupancy,
    RESTORATIONS_PATH, Restoration, RestoreOutcome, WAIT_HEADER,
};
use aegis_application::{
    Content, Listing, Patience, RestoreError, RestorePorts, RestoreTarget, RestoreTicket,
    RestoreVerdict, Restorer,
};
use aegis_domain::{Archive, HostName};
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, OwnedMutexGuard, TryLockError};
use tokio::task::JoinHandle;

use super::refusal::Refusal;
use super::volume_address::{ArchiveAddress, VolumeAddress};
use crate::{DockerBackup, FsVault, SystemCalendar};

/// The restorer of the agent: Docker drives the volumes, the filesystem keeps the archives.
pub(super) type Restoring = Restorer<DockerBackup, FsVault, SystemCalendar>;

/// A chunk of an archive is read and sent at a time.
const CHUNK: usize = 64 * 1024;

/// What the restore handlers work with.
pub(super) struct Restore {
    host: HostName,
    restorer: Restoring,
    turn: Arc<Mutex<()>>,
}

impl Restore {
    /// The restore routes of `host`, which take `turn` while they work.
    pub(super) const fn new(host: HostName, restorer: Restoring, turn: Arc<Mutex<()>>) -> Self {
        Self {
            host,
            restorer,
            turn,
        }
    }

    fn require_own(&self, address: &VolumeAddress) -> Result<(), Refusal> {
        let named = address.host()?;
        let own = named == self.host;
        let found = own.then_some(());
        found.ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, &"this agent serves another host"))
    }

    fn busy(&self) -> Result<OwnedMutexGuard<()>, Refusal> {
        Arc::clone(&self.turn).try_lock_owned().map_err(busy)
    }
}

fn busy(_busy: TryLockError) -> Refusal {
    let reason = "the agent is busy with a reconcile, a backup or a restore: try again";
    Refusal::new(StatusCode::CONFLICT, &reason).retry_after(Duration::from_secs(30))
}

/// The restore routes, to be served behind the check that admits the controller alone.
pub(super) fn routes(restore: Restore) -> Router {
    Router::new()
        .route(ARCHIVES_PATH, get(list))
        .route(ARCHIVE_PATH, get(read))
        .route(RESTORATIONS_PATH, post(restore_volume))
        .with_state(Arc::new(restore))
}

fn refused(error: &RestoreError) -> Refusal {
    let status = match error {
        RestoreError::Undeclared | RestoreError::NoArchive => StatusCode::NOT_FOUND,
        RestoreError::SafetyKept(_) => StatusCode::CONFLICT,
        RestoreError::Unavailable(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    Refusal::new(status, error)
}

fn listed(listing: &Listing) -> ArchiveListing {
    let names = listing.archives().iter().map(Archive::file_name);
    let occupancy = match listing.content() {
        Content::Empty => Occupancy::Empty,
        Content::Occupied => Occupancy::Occupied,
    };
    ArchiveListing::new(names.collect(), occupancy)
}

async fn list(
    State(restore): State<Arc<Restore>>,
    Path(address): Path<VolumeAddress>,
) -> Result<Json<ArchiveListing>, Refusal> {
    restore.require_own(&address)?;
    let target = address.target()?;
    let _turn = restore.busy()?;
    let found = restore.restorer.listing(&target).await;
    found
        .map(|listing| Json(listed(&listing)))
        .map_err(|error| refused(&error))
}

/// A chunk of a file, or the error that stopped the read, and the file to read on from.
struct Pull {
    chunk: Result<Vec<u8>, std::io::Error>,
    file: tokio::fs::File,
}

/// The next chunk of `file`, none at its end.
async fn pull(mut file: tokio::fs::File) -> Option<Pull> {
    let mut chunk = vec![0; CHUNK];
    let read = tokio::io::AsyncReadExt::read(&mut file, &mut chunk).await;
    let count = match read {
        Ok(0) => return None,
        Ok(count) => count,
        Err(error) => {
            return Some(Pull {
                chunk: Err(error),
                file,
            });
        }
    };
    chunk.truncate(count);
    Some(Pull {
        chunk: Ok(chunk),
        file,
    })
}

/// The bytes of `file` as a stream of chunks.
fn chunks(file: tokio::fs::File) -> Body {
    let step = |file| async move { pull(file).await.map(|each| (each.chunk, each.file)) };
    Body::from_stream(futures_util::stream::unfold(file, step))
}

async fn read(
    State(restore): State<Arc<Restore>>,
    Path(address): Path<ArchiveAddress>,
) -> Result<Body, Refusal> {
    restore.require_own(address.volume())?;
    let target = address.volume().target()?;
    let archive = address.archive()?;
    let guard = restore.busy()?;
    let located = restore.restorer.archive_file(&target, &archive).await;
    drop(guard);
    let path = located.map_err(|error| refused(&error))?;
    let file = tokio::fs::File::open(path.as_str()).await;
    let gone = |_| Refusal::new(StatusCode::NOT_FOUND, &"the archive cannot be opened");
    file.map(chunks).map_err(gone)
}

/// The spool file of a restore, deleted when it goes out of scope.
struct Spool {
    path: PathBuf,
}

impl Drop for Spool {
    fn drop(&mut self) {
        std::fs::remove_file(&self.path).ok();
    }
}

fn stopped_early() -> Refusal {
    Refusal::new(
        StatusCode::BAD_REQUEST,
        &"the archive stopped before its end",
    )
}

/// Write the body to the file of `ticket`, readable by the agent alone. Nothing of a body that
/// stops early or has nothing in it is kept.
async fn spool(ticket: &RestoreTicket, body: Body) -> Result<Spool, Refusal> {
    let spool = Spool {
        path: PathBuf::from(ticket.spool().as_str()),
    };
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    let file = options.open(&spool.path).await;
    let mut file =
        file.map_err(|_| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, &"cannot spool"))?;
    let mut stream = body.into_data_stream();
    let mut written = 0_usize;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| stopped_early())?;
        file.write_all(&chunk).await.map_err(|_| stopped_early())?;
        written = written.saturating_add(chunk.len());
    }
    file.flush().await.map_err(|_| stopped_early())?;
    (written > 0).then_some(spool).ok_or_else(stopped_early)
}

fn patience_of(headers: &HeaderMap) -> Result<Patience, Refusal> {
    let Some(given) = headers.get(WAIT_HEADER) else {
        return Ok(Patience::new(Duration::from_secs(DEFAULT_WAIT_SECONDS)));
    };
    let seconds = given
        .to_str()
        .ok()
        .and_then(|text| text.parse::<u64>().ok());
    let seconds = seconds.filter(|count| *count > 0);
    let seconds = seconds.ok_or_else(|| {
        Refusal::new(
            StatusCode::BAD_REQUEST,
            &"the wait is a number of seconds above zero",
        )
    })?;
    Ok(Patience::new(Duration::from_secs(
        seconds.min(MAX_WAIT_SECONDS),
    )))
}

fn restoration_of(verdict: &RestoreVerdict) -> Restoration {
    match verdict {
        RestoreVerdict::Restored(detail) => {
            Restoration::new(RestoreOutcome::Restored, detail.as_str())
        }
        RestoreVerdict::RolledBack(detail) => {
            Restoration::new(RestoreOutcome::RolledBack, detail.as_str())
        }
        RestoreVerdict::Failed(detail) => Restoration::new(RestoreOutcome::Failed, detail.as_str()),
    }
}

/// What a restore holds while it runs: the turn, and the file it spooled its archive to.
struct Held {
    turn: OwnedMutexGuard<()>,
    spool: Option<Spool>,
}

impl Held {
    const fn of(turn: OwnedMutexGuard<()>) -> Self {
        Self { turn, spool: None }
    }

    fn spool_in(&mut self, spool: Spool) {
        self.spool = Some(spool);
    }

    /// Delete the spool file, then let the next reconcile, backup or restore go on.
    fn release(self) {
        drop(self.spool);
        drop(self.turn);
    }
}

/// Everything that holds the stack: it runs in a task of its own, with the turn and the spool file
/// it owns, so a caller that hangs up cannot stop it half way.
async fn carry_out(restore: Arc<Restore>, ticket: RestoreTicket, held: Held) -> Restoration {
    let verdict = restore.restorer.restore(&ticket).await;
    held.release();
    restoration_of(&verdict)
}

/// Check the restore, take the turn, spool the archive and start the restore in a task of its own.
async fn start(
    restore: &Arc<Restore>,
    target: &RestoreTarget,
    request: Request,
) -> Result<JoinHandle<Restoration>, Refusal> {
    let patience = patience_of(request.headers())?;
    let mut held = Held::of(restore.busy()?);
    let ticket = restore.restorer.ticket(target, patience).await;
    let ticket = ticket.map_err(|error| refused(&error))?;
    held.spool_in(spool(&ticket, request.into_body()).await?);
    Ok(tokio::spawn(carry_out(Arc::clone(restore), ticket, held)))
}

async fn restore_volume(
    State(restore): State<Arc<Restore>>,
    Path(address): Path<VolumeAddress>,
    request: Request,
) -> Result<Json<Restoration>, Refusal> {
    restore.require_own(&address)?;
    let target = address.target()?;
    let task = start(&restore, &target, request).await?;
    let failed = |_| {
        Refusal::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            &"the restore task failed",
        )
    };
    task.await.map(Json).map_err(failed)
}

/// The agent's restorer, made from the same pieces as its backups.
pub(super) const fn restorer(
    host: HostName,
    repository: aegis_application::Repository,
    docker: DockerBackup,
) -> Restoring {
    let ports = RestorePorts::new(docker, FsVault, SystemCalendar);
    Restorer::new(host, repository, ports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_vault::SPOOL_PREFIX;

    #[test]
    fn the_wait_defaults_and_is_capped() {
        let none = HeaderMap::new();
        let default = patience_of(&none).unwrap();
        assert_eq!(default.length(), Duration::from_secs(DEFAULT_WAIT_SECONDS));
        let mut huge = HeaderMap::new();
        huge.insert(WAIT_HEADER, "999999".parse().unwrap());
        let capped = patience_of(&huge).unwrap();
        assert_eq!(capped.length(), Duration::from_secs(MAX_WAIT_SECONDS));
    }

    #[test]
    fn a_wait_that_is_not_a_positive_number_is_refused() {
        for bad in ["0", "soon", "-1", ""] {
            let mut headers = HeaderMap::new();
            headers.insert(WAIT_HEADER, bad.parse().unwrap());
            assert!(patience_of(&headers).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_spool_prefix_is_what_the_vault_sweeps() {
        assert!(".restore-5.tar".starts_with(SPOOL_PREFIX));
    }
}
