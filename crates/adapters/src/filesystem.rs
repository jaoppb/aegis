//! Reads a repository checkout from the local filesystem.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use aegis_application::{DirEntry, EntryKind, EntryName, Reason, RepoSource, SourceError};
use aegis_domain::RepoPath;

/// A [`RepoSource`] over a directory on disk.
#[derive(Debug, Clone)]
pub struct FsRepo {
    root: PathBuf,
}

impl FsRepo {
    /// Read the repository checked out at `root`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The path on disk, once no component below the root is a symlink. A missing component is
    /// a `NotFound` error.
    fn resolve(&self, path: &RepoPath) -> std::io::Result<PathBuf> {
        walk_without_symlinks(&self.root, Path::new(path.as_str()))
    }
}

fn walk_without_symlinks(root: &Path, relative: &Path) -> std::io::Result<PathBuf> {
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        require_no_symlink(&current)?;
    }
    Ok(current)
}

/// Refuse a symlink at `path`, so a committed link in any component cannot walk the loader out of
/// the checkout.
fn require_no_symlink(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_symlink() {
        return Err(std::io::Error::other("a symlink is not followed"));
    }
    Ok(())
}

fn exists(result: std::io::Result<PathBuf>) -> std::io::Result<bool> {
    match result {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn failure(path: &RepoPath) -> impl Fn(std::io::Error) -> SourceError {
    let path = path.clone();
    move |error| SourceError::new(path.clone(), Reason::new(&error))
}

fn entry(item: std::io::Result<std::fs::DirEntry>) -> std::io::Result<DirEntry> {
    let item = item?;
    let name = EntryName::new(item.file_name().to_string_lossy());
    let kind = if item.file_type()?.is_dir() {
        EntryKind::Directory
    } else {
        EntryKind::Other
    };
    Ok(DirEntry::new(name, kind))
}

/// The largest file the loader reads. Compose and policy files are small; the cap keeps a
/// committed oversized file from exhausting memory.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Read a regular file without following a symlink, so a committed link cannot pull in a file from
/// outside the checkout, and refuse anything over [`MAX_FILE_BYTES`].
fn read_regular_file(path: &Path) -> std::io::Result<String> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut text = String::new();
    File::open(path)?
        .take(MAX_FILE_BYTES.saturating_add(1))
        .read_to_string(&mut text)?;
    if u64::try_from(text.len()).map_or(true, |len| len > MAX_FILE_BYTES) {
        return Err(std::io::Error::other("file is too large"));
    }
    Ok(text)
}

/// Refuse a symlink in place of a directory, so a committed `hosts` or `aegis` link cannot walk
/// the loader out of the checkout.
fn require_directory(path: &Path) -> std::io::Result<()> {
    if !std::fs::symlink_metadata(path)?.is_dir() {
        return Err(std::io::Error::other("not a directory"));
    }
    Ok(())
}

impl RepoSource for FsRepo {
    fn contains(&self, path: &RepoPath) -> Result<bool, SourceError> {
        exists(self.resolve(path)).map_err(failure(path))
    }

    fn list_dir(&self, path: &RepoPath) -> Result<Vec<DirEntry>, SourceError> {
        let dir = self.resolve(path).map_err(failure(path))?;
        require_directory(&dir).map_err(failure(path))?;
        let listing = std::fs::read_dir(dir).map_err(failure(path))?;
        listing
            .map(entry)
            .collect::<std::io::Result<_>>()
            .map_err(failure(path))
    }

    fn read_file(&self, path: &RepoPath) -> Result<String, SourceError> {
        let file = self.resolve(path).map_err(failure(path))?;
        read_regular_file(&file).map_err(failure(path))
    }
}
