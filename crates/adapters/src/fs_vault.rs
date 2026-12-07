//! The backup folder on the host's filesystem, and the host's clock.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aegis_application::{Calendar, Reason, Vault};
use aegis_domain::{Archive, Archives, HostPath, Moment};
use tokio::fs::DirBuilder;

/// Keeps archives as files of a directory. A folder is created readable by its owner only.
#[derive(Debug, Clone, Copy, Default)]
pub struct FsVault;

fn context(step: &str, error: &std::io::Error) -> Reason {
    Reason::new(&format!("{step}: {error}"))
}

fn file_in(folder: &HostPath, name: &str) -> PathBuf {
    Path::new(folder.as_str()).join(name)
}

async fn create(folder: &Path) -> Result<(), Reason> {
    let mut builder = DirBuilder::new();
    builder.recursive(true).mode(0o700);
    let made = builder.create(folder).await;
    made.map_err(|error| context("cannot create the backup folder", &error))
}

async fn names(folder: &Path) -> std::io::Result<Vec<String>> {
    let mut entries = tokio::fs::read_dir(folder).await?;
    let mut found = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        found.extend(entry.file_name().to_str().map(str::to_owned));
    }
    Ok(found)
}

async fn forget(path: &Path) -> std::io::Result<()> {
    match tokio::fs::remove_file(path).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Whether `name` is a file no run is working on any more: a half-written archive, or the spool of
/// a restore that was cut short.
fn is_stale(name: &str) -> bool {
    Archive::is_partial(name) || name.starts_with(SPOOL_PREFIX)
}

/// The start of the name of the file a restore spools its archive to.
pub const SPOOL_PREFIX: &str = ".restore-";

/// Delete the half-written files an earlier run left: runs never overlap, so any is stale.
async fn clear_partials(folder: &Path, names: &[String]) -> Result<(), Reason> {
    for name in names.iter().filter(|name| is_stale(name)) {
        let gone = forget(&folder.join(name)).await;
        gone.map_err(|error| context("cannot delete a half-written archive", &error))?;
    }
    Ok(())
}

impl Vault for FsVault {
    async fn archives(&self, folder: &HostPath) -> Result<Archives, Reason> {
        let path = Path::new(folder.as_str());
        create(path).await?;
        let listed = names(path).await;
        let listed = listed.map_err(|error| context("cannot read the backup folder", &error))?;
        clear_partials(path, &listed).await?;
        Ok(listed
            .iter()
            .filter_map(|name| Archive::parse(name))
            .collect())
    }

    async fn publish(&self, folder: &HostPath, archive: &Archive) -> Result<(), Reason> {
        let partial = file_in(folder, &archive.partial_name());
        let done = file_in(folder, &archive.file_name());
        let moved = tokio::fs::rename(partial, done).await;
        moved.map_err(|error| context("cannot finish the archive", &error))
    }

    async fn abandon(&self, folder: &HostPath, archive: &Archive) -> Result<(), Reason> {
        let gone = forget(&file_in(folder, &archive.partial_name())).await;
        gone.map_err(|error| context("cannot delete the half-written archive", &error))
    }

    async fn discard(&self, folder: &HostPath, archive: &Archive) -> Result<(), Reason> {
        let gone = forget(&file_in(folder, &archive.file_name())).await;
        gone.map_err(|error| context("cannot delete an old archive", &error))
    }
}

/// The host's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemCalendar;

impl Calendar for SystemCalendar {
    fn now(&self) -> Moment {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        Moment::from_seconds(since.map(|elapsed| elapsed.as_secs()).unwrap_or_default())
    }
}
