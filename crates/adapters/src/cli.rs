//! What the CLI adapters share: which environment each external program inherits and how an
//! unsuccessful exit is reported without its output, so nothing a command carries can leak.

use aegis_application::{ProcessOutput, Reason};

/// The environment Compose inherits from the agent, and nothing else, so `COMPOSE_FILE`,
/// `COMPOSE_PROJECT_NAME` and the like in the agent's environment cannot change what runs.
pub const COMPOSE_INHERITED: [&str; 10] = [
    "PATH",
    "HOME",
    "DOCKER_HOST",
    "DOCKER_CONTEXT",
    "DOCKER_CONFIG",
    "DOCKER_CLI_PLUGIN_DIRS",
    "DOCKER_CERT_PATH",
    "DOCKER_TLS_VERIFY",
    "XDG_RUNTIME_DIR",
    "SSL_CERT_FILE",
];

/// The environment git inherits from the agent, and nothing else: no `GIT_DIR`, `GIT_WORK_TREE`
/// or `GIT_SSH_COMMAND` can redirect it.
pub const GIT_INHERITED: [&str; 6] = [
    "PATH",
    "HOME",
    "SSH_AUTH_SOCK",
    "XDG_CONFIG_HOME",
    "SSL_CERT_FILE",
    "GIT_SSL_CAINFO",
];

/// Whether `output` is a success, as a [`Reason`] that names `program` and the exit status but
/// never its output.
///
/// # Errors
///
/// Returns a [`Reason`] when the program exited unsuccessfully.
pub fn succeeded(output: &ProcessOutput, program: &str) -> Result<(), Reason> {
    if output.exit().succeeded() {
        return Ok(());
    }
    Err(Reason::new(&format!(
        "{program} exited with {}",
        output.exit()
    )))
}
