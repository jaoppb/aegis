//! The aegis-controller binary.

use std::process::ExitCode;

use aegis_adapters::api::{EmbeddedFile, ServeError, Shell, serve_controller_from_env};
use aegis_adapters::exit_code_of;
use aegis_adapters::logging::{self, Defaults, LoggingError};

/// The files of the dashboard, which `build.rs` lists.
#[cfg(feature = "dashboard")]
const DASHBOARD: &[EmbeddedFile] = include!(concat!(env!("OUT_DIR"), "/dashboard.rs"));

/// A build without the `dashboard` feature carries no files.
#[cfg(not(feature = "dashboard"))]
const DASHBOARD: &[EmbeddedFile] = &[];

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

fn main() -> ExitCode {
    exit_code_of(run())
}

fn run() -> Result<(), ControllerError> {
    logging::install(Defaults::Service)?;
    Ok(serve_controller_from_env(Shell::embedded(DASHBOARD))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_binary_carries_a_dashboard_exactly_when_it_is_built_with_one() {
        let embedded = Shell::embedded(DASHBOARD).is_some();
        assert_eq!(embedded, cfg!(feature = "dashboard"));
    }
}
