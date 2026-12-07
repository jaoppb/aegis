//! The aegis-agent binary.

use aegis_adapters::api::{ServeError, serve_agent_from_env};
use aegis_adapters::logging::{self, Defaults, LoggingError};
use aegis_adapters::{HandoffError, handoff_from_arguments};

/// Why the agent stopped.
#[derive(Debug, thiserror::Error)]
enum AgentError {
    /// Logging could not be set up.
    #[error(transparent)]
    Logging(#[from] LoggingError),
    /// The server stopped.
    #[error(transparent)]
    Serve(#[from] ServeError),
    /// The upgrade helper stopped.
    #[error(transparent)]
    Handoff(#[from] HandoffError),
}

fn main() -> Result<(), AgentError> {
    logging::install(Defaults::Service)?;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.split_first() {
        Some((command, rest)) if command == "handoff" => Ok(handoff_from_arguments(rest)?),
        _ => Ok(serve_agent_from_env()?),
    }
}
