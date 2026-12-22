//! A scratch path under the temporary directory that is removed when the test is done.

use std::ops::Deref;
use std::path::{Path, PathBuf};

/// The path `<temp dir>/aegis-<label>-<pid>`, which the guard removes (a directory or a file) on
/// drop. The path is not created: the test makes the directory or file it needs.
#[derive(Debug)]
pub struct TempRoot(PathBuf);

impl TempRoot {
    /// A fresh path for `label`: anything left at it by an earlier run is removed first.
    #[must_use]
    pub fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("aegis-{label}-{}", std::process::id()));
        let root = Self(path);
        root.remove();
        root
    }

    fn remove(&self) {
        std::fs::remove_dir_all(&self.0).ok();
        std::fs::remove_file(&self.0).ok();
    }
}

impl Deref for TempRoot {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempRoot {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl From<&TempRoot> for PathBuf {
    fn from(root: &TempRoot) -> Self {
        root.0.clone()
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        self.remove();
    }
}
