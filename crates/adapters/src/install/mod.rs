//! The adapters of `aegis install`.
//!
//! They cover the host's age key, the checkout and the stack files, the `sops` encryption of the
//! controller's credentials, the sidecar state check and the compose runner.

mod credentials;
mod docker;
mod encrypt;
mod fleet;
mod host;
mod progress;
mod record;
mod timestamp;

pub use credentials::{CredentialsError, OAuthEnvironment};
pub use docker::ComposeStacks;
pub use encrypt::SopsEncrypt;
pub use host::{DockerEnvironment, Layout, LocalHost};
pub use progress::LineProgress;
pub use record::{FileRecords, RECORD_FILE};
