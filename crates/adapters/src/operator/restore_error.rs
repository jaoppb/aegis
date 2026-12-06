//! Why `aegis restore` could not complete.

use super::decrypting::DecryptFailure;
use super::identity::IdentityError;
use crate::api::ClientError;

/// `aegis restore` could not complete.
#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    /// The age identity cannot be used.
    #[error("{0}")]
    Identity(#[from] IdentityError),
    /// The controller could not be called, or refused.
    #[error("the controller could not be called: {0}")]
    Controller(ClientError),
    /// The archive could not be decrypted.
    #[error("{0}")]
    Decrypt(#[from] DecryptFailure),
    /// The volume has no archives.
    #[error("the volume has no archives")]
    NoArchives,
    /// The archive that was asked for is not among the volume's.
    #[error("the volume has no archive `{0}`: list them with --list")]
    UnknownArchive(String),
    /// The volume holds data, the operator was not asked and did not pass `--yes`.
    #[error(
        "the volume holds data that the restore overwrites: pass --yes, or run it in a terminal"
    )]
    NeedsConsent,
    /// The operator answered no.
    #[error("not restored: the volume was left alone")]
    Declined,
}
