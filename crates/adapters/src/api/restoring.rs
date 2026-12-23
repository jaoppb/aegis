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
    ARCHIVE_PATH, ARCHIVES_PATH, ArchiveListing, Occupancy, ProblemKind, RESTORATIONS_PATH,
    Restoration, RestoreOutcome,
};
use aegis_application::{
    Content, Listing, Patience, RestoreError, RestorePorts, RestoreTarget, RestoreTicket,
    RestoreVerdict, Restorer,
};
use aegis_domain::{Archive, HostName};
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, OwnedMutexGuard, TryLockError};
use tokio::task::JoinHandle;

use super::extract::Named;
use super::refusal::{Refusal, internal, malformed};
use super::volume_address::{ArchiveAddress, VolumeAddress, wait_seconds};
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
        found.ok_or_else(other_host)
    }

    fn busy(&self) -> Result<OwnedMutexGuard<()>, Refusal> {
        Arc::clone(&self.turn).try_lock_owned().map_err(busy)
    }
}

fn other_host() -> Refusal {
    let detail = "this agent serves another host";
    Refusal::new(StatusCode::NOT_FOUND, ProblemKind::OtherHost, &detail)
}

fn busy(_busy: TryLockError) -> Refusal {
    let reason = "the agent is busy with a reconcile, a backup or a restore: try again";
    Refusal::new(StatusCode::CONFLICT, ProblemKind::Busy, &reason)
        .retry_after(Duration::from_secs(30))
}

/// The restore routes, to be served behind the check that admits the controller alone.
pub(super) fn routes(restore: Restore) -> Router {
    Router::new()
        .route(ARCHIVES_PATH, get(list))
        .route(ARCHIVE_PATH, get(read))
        .route(RESTORATIONS_PATH, post(restore_volume))
        .with_state(Arc::new(restore))
}

/// Why a restore was refused. The fixed texts are the ones of [`RestoreError`]; what stands in
/// the way of a restore that cannot run can be Docker's own words, so it stays out of the body.
fn refused(error: &RestoreError) -> Refusal {
    match error {
        RestoreError::Undeclared => Refusal::new(
            StatusCode::NOT_FOUND,
            ProblemKind::NoSuchVolume,
            &"the stack does not declare that volume under [backup]",
        ),
        RestoreError::NoArchive => Refusal::new(
            StatusCode::NOT_FOUND,
            ProblemKind::NoSuchArchive,
            &"the volume has no such archive",
        ),
        RestoreError::SafetyKept(_) => Refusal::new(
            StatusCode::CONFLICT,
            ProblemKind::SafetyKept,
            &"the safety volume `aegis-<stack>_<volume>-pre-restore` of an earlier restore is \
still there: check it, then remove it",
        ),
        RestoreError::Unavailable(_) => Refusal::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ProblemKind::RestoreFailed,
            &"the restore cannot run on this host now",
        ),
    }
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
    address: Named<VolumeAddress>,
) -> Result<Json<ArchiveListing>, Refusal> {
    let address = address.into_inner();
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

/// Why the file of an archive could not be opened, in a fixed text.
fn unopened(error: &std::io::Error) -> Refusal {
    let detail = match error.kind() {
        std::io::ErrorKind::PermissionDenied => {
            "the archive cannot be opened: the agent's user may not read it, the next backup of \
the stack hands it over"
        }
        _ => "the archive cannot be opened",
    };
    Refusal::new(StatusCode::NOT_FOUND, ProblemKind::NoSuchArchive, &detail)
}

async fn read(
    State(restore): State<Arc<Restore>>,
    address: Named<ArchiveAddress>,
) -> Result<Body, Refusal> {
    let address = address.into_inner();
    restore.require_own(address.volume())?;
    let target = address.volume().target()?;
    let archive = address.archive()?;
    let guard = restore.busy()?;
    let located = restore.restorer.archive_file(&target, &archive).await;
    drop(guard);
    let path = located.map_err(|error| refused(&error))?;
    let file = tokio::fs::File::open(path.as_str()).await;
    file.map(chunks).map_err(|error| unopened(&error))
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
    malformed(&"the archive stopped before its end")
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
    let mut file = file.map_err(|_| internal("cannot spool the archive"))?;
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
    Ok(Patience::new(Duration::from_secs(wait_seconds(headers)?)))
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
    const fn holding(turn: OwnedMutexGuard<()>) -> Self {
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
    let mut held = Held::holding(restore.busy()?);
    let ticket = restore.restorer.ticket(target, patience).await;
    let ticket = ticket.map_err(|error| refused(&error))?;
    held.spool_in(spool(&ticket, request.into_body()).await?);
    Ok(tokio::spawn(carry_out(Arc::clone(restore), ticket, held)))
}

async fn restore_volume(
    State(restore): State<Arc<Restore>>,
    address: Named<VolumeAddress>,
    request: Request,
) -> Result<Json<Restoration>, Refusal> {
    let address = address.into_inner();
    restore.require_own(&address)?;
    let target = address.target()?;
    let task = start(&restore, &target, request).await?;
    let failed = |_| {
        Refusal::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ProblemKind::RestoreFailed,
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
    use crate::SPOOL_PREFIX;

    use aegis_api::version_1::{Problem, ProblemKind};
    use aegis_application::RestoreError;

    use super::{refused, unopened};

    fn problem_of(error: &RestoreError) -> Problem {
        refused(error).problem().clone()
    }

    #[test]
    fn what_stands_in_the_way_of_a_restore_never_reaches_the_body() {
        let docker = RestoreError::Unavailable("docker: secret-text".to_owned());
        let problem = problem_of(&docker);
        assert_eq!(problem.kind(), ProblemKind::RestoreFailed);
        assert!(!problem.detail().contains("secret-text"));
    }

    #[test]
    fn each_refused_restore_has_its_own_kind_and_status() {
        let kept = problem_of(&RestoreError::SafetyKept("web_data_safety".to_owned()));
        let undeclared = problem_of(&RestoreError::Undeclared);
        let missing = problem_of(&RestoreError::NoArchive);
        let kinds = [kept.kind(), undeclared.kind(), missing.kind()];
        let expected = [
            ProblemKind::SafetyKept,
            ProblemKind::NoSuchVolume,
            ProblemKind::NoSuchArchive,
        ];
        assert_eq!(kinds, expected);
        let statuses = [kept.status(), undeclared.status(), missing.status()];
        assert_eq!(statuses, [409, 404, 404]);
    }

    #[test]
    fn an_archive_the_agent_may_not_read_is_told_apart_from_one_that_is_gone() {
        let denied = unopened(&std::io::ErrorKind::PermissionDenied.into());
        let gone = unopened(&std::io::ErrorKind::NotFound.into());
        assert!(denied.problem().detail().contains("may not read it"));
        assert_eq!(gone.problem().detail(), "the archive cannot be opened");
        assert_eq!(denied.problem().kind(), ProblemKind::NoSuchArchive);
        assert_eq!(denied.problem().status(), 404);
    }

    #[test]
    fn the_spool_file_is_swept_like_a_half_written_archive() {
        assert!(".restore-5.tar".starts_with(SPOOL_PREFIX));
    }
}
