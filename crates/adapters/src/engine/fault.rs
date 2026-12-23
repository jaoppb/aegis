//! Why an Engine API call failed, in words of Aegis's own.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::Reason;
use bollard::errors::Error;

use super::DockerEndpointError;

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
    Answered { status: u16 },
    #[error("the request to the Docker daemon failed")]
    Failed,
}

impl From<Error> for Fault {
    fn from(error: Error) -> Self {
        match error {
            Error::DockerResponseServerError { status_code, .. } => Self::Answered {
                status: status_code,
            },
            _ => Self::Failed,
        }
    }
}

impl From<Fault> for Reason {
    fn from(fault: Fault) -> Self {
        Self::new(&fault)
    }
}
