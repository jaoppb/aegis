//! Why an Engine API call failed, in words of Aegis's own.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::Reason;
use bollard::errors::Error;

use super::DockerEndpointError;

/// The status of an addressed thing that is not there.
const NOT_FOUND: u16 = 404;

/// Why a call did not succeed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Fault {
    #[error(transparent)]
    Endpoint(#[from] DockerEndpointError),
    #[error("cannot reach the Docker daemon at {}", .0.display())]
    Unreachable(PathBuf),
    #[error("the Docker daemon did not answer within {} seconds", .0.as_secs())]
    Elapsed(Duration),
    #[error("the Docker daemon answered {status}")]
    Answered { status: u16, message: String },
    #[error("the request to the Docker daemon failed")]
    Failed,
}

impl From<Error> for Fault {
    fn from(error: Error) -> Self {
        match error {
            Error::DockerResponseServerError {
                status_code,
                message,
            } => Self::Answered {
                status: status_code,
                message,
            },
            _ => Self::Failed,
        }
    }
}

impl Fault {
    /// Whether the daemon answered that the thing does not exist.
    pub(crate) const fn is_missing(&self) -> bool {
        matches!(
            self,
            Self::Answered {
                status: NOT_FOUND,
                ..
            }
        )
    }

    /// The reason with the daemon's message, for calls whose message cannot quote a secret.
    pub(crate) fn quoted(&self) -> Reason {
        match self {
            Self::Answered { status, message } => Reason::new(&format!(
                "the Docker daemon answered {status}: {}",
                message.trim()
            )),
            _ => Reason::new(self),
        }
    }
}

impl From<Fault> for Reason {
    fn from(fault: Fault) -> Self {
        Self::new(&fault)
    }
}
