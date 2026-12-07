//! The aegis-controller binary.

use aegis_adapters::api::{ServeError, serve_controller_from_env};
use aegis_adapters::logging::{self, Defaults, LoggingError};

/// Why the controller stopped.
#[derive(Debug, thiserror::Error)]
enum ControllerError {
    /// Logging could not be set up.
    #[error(transparent)]
    Logging(#[from] LoggingError),
    /// The server stopped.
    #[error(transparent)]
    Serve(#[from] ServeError),
}

fn main() -> Result<(), ControllerError> {
    logging::install(Defaults::Service)?;
    Ok(serve_controller_from_env()?)
}
