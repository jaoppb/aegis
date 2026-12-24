//! The ports that decrypt a stack's secrets and keep the plaintext on a volatile store.
//!
//! File secrets stay for as long as their stack exists, everything else for the length of a
//! deploy. The plaintext never reaches a log, an error or persistent disk.

use std::future::Future;

use aegis_domain::{HostPath, ProjectName, Secret, SlotName};

use crate::source::Reason;

/// Why a file could not be decrypted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecryptError {
    /// The file does not exist.
    #[error("the file is missing")]
    Missing,
    /// The file exists but could not be decrypted, for instance because it is not encrypted to
    /// this host's key. The reason never holds the decryption tool's output.
    #[error("decryption failed: {0}")]
    Failed(Reason),
}

/// Decrypts a file with the host's own key.
pub trait SecretDecryptor {
    /// The plaintext of the encrypted file at `file`.
    ///
    /// # Errors
    ///
    /// Returns [`DecryptError::Missing`] when there is no such file and
    /// [`DecryptError::Failed`] when it cannot be decrypted.
    fn decrypt(&self, file: &HostPath)
    -> impl Future<Output = Result<Secret, DecryptError>> + Send;
}

/// Where a placed secret goes: a named file of one project's workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    project: ProjectName,
    name: SlotName,
}

impl Slot {
    /// The file `name` of the workspace of `project`.
    #[must_use]
    pub const fn new(project: ProjectName, name: SlotName) -> Self {
        Self { project, name }
    }

    /// The project whose workspace holds the file.
    #[must_use]
    pub const fn project(&self) -> &ProjectName {
        &self.project
    }

    /// The file name inside the workspace.
    #[must_use]
    pub const fn name(&self) -> &SlotName {
        &self.name
    }
}

/// Keeping or removing the plaintext failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("secret store failed: {0}")]
pub struct StoreError(Reason);

impl StoreError {
    /// A failure for `reason`.
    #[must_use]
    pub const fn new(reason: Reason) -> Self {
        Self(reason)
    }
}

/// What a sweep could not remove, such as a directory another user left behind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Leftovers(Vec<HostPath>);

impl Leftovers {
    /// Nothing left.
    #[must_use]
    pub const fn none() -> Self {
        Self(Vec::new())
    }

    /// The same leftovers and `path`.
    #[must_use]
    pub fn with(mut self, path: HostPath) -> Self {
        self.0.push(path);
        self
    }

    /// How many paths are left.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether nothing is left.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The paths left.
    pub fn iter(&self) -> std::slice::Iter<'_, HostPath> {
        self.0.iter()
    }
}

impl<'paths> IntoIterator for &'paths Leftovers {
    type Item = &'paths HostPath;
    type IntoIter = std::slice::Iter<'paths, HostPath>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// A volatile, private place for decrypted files. An implementation refuses to keep a file
/// anywhere that survives a reboot.
pub trait SecretStore {
    /// Write `content` to `slot` and give back its absolute path.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the store is not volatile or the file cannot be written.
    fn place(
        &self,
        slot: &Slot,
        content: &Secret,
    ) -> impl Future<Output = Result<HostPath, StoreError>> + Send;

    /// Remove the files placed for `project` that only its deploy needed, keeping the file
    /// secrets (see [`SlotName::kept`]) its containers mount.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when plaintext that should be gone may remain.
    fn scrub(&self, project: &ProjectName) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Remove the kept file secrets of `project` that are not among `declared`.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when plaintext that should be gone may remain.
    fn retain(
        &self,
        project: &ProjectName,
        declared: &[SlotName],
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Remove everything placed for `project`. Removing nothing is not an error.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when plaintext may remain.
    fn discard(&self, project: &ProjectName)
    -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Remove what a previous run left that only a deploy needed, such as after a crash, keeping
    /// the file secrets, and give back what it was not allowed to remove.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when a removal fails for a reason other than permission.
    fn sweep(&self) -> impl Future<Output = Result<Leftovers, StoreError>> + Send;
}
