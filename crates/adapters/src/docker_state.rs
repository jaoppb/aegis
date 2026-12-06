//! The `docker run` adapter of the [`StateProbe`] port: looks for the node identity in a
//! sidecar state volume of a project.

use std::time::Duration;

use aegis_application::{
    Execute, ProcessRequest, Program, Reason, STATE_DIRECTORY, STATE_FILE, StateLocation,
    StateProbe, StateVolume, Surroundings,
};

use crate::cli;
use crate::tokio_runtime::TokioRunner;

/// How long the probe may take; it may have to pull the sidecar image first.
const PROBE_TIMEOUT: Duration = Duration::from_mins(5);

/// What `test -s` exits with when the file is missing or empty.
const NOT_FOUND: i32 = 1;

/// Inspects the state volume with a throw-away container, rootless or rootful: the socket comes
/// from the inherited `DOCKER_HOST`. The container has no network and mounts the volume read-only.
#[derive(Debug, Clone)]
pub struct DockerStateProbe<Run = TokioRunner> {
    program: String,
    runner: Run,
}

impl Default for DockerStateProbe {
    fn default() -> Self {
        Self::with_program("docker")
    }
}

impl DockerStateProbe {
    /// A probe that runs the `program` executable.
    #[must_use]
    pub fn with_program<Name: Into<String>>(program: Name) -> Self {
        Self::with_runner(program, TokioRunner::default())
    }
}

impl<Run> DockerStateProbe<Run> {
    /// A probe that runs the `program` executable with `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>>(program: Name, runner: Run) -> Self {
        Self {
            program: program.into(),
            runner,
        }
    }

    fn request(&self, location: &StateLocation) -> ProcessRequest {
        let (project, volume) = (location.project(), location.volume());
        let volume = format!("{project}_{volume}:{STATE_DIRECTORY}:ro");
        let file = format!("{STATE_DIRECTORY}/{STATE_FILE}");
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        let request = ProcessRequest::new(Program::new(&self.program), surroundings);
        let arguments = ["run", "--rm", "--network", "none", "--entrypoint", "test"];
        request.arguments(arguments).arguments([
            "-v",
            &volume,
            location.images().tailscale(),
            "-s",
            &file,
        ])
    }
}

impl<Run: Execute> StateProbe for DockerStateProbe<Run> {
    async fn probe(&self, location: &StateLocation) -> Result<StateVolume, Reason> {
        let request = self.request(location);
        let output = self.runner.execute(&request, PROBE_TIMEOUT).await?;
        match output.exit().exit_code() {
            Some(0) => Ok(StateVolume::Populated),
            Some(NOT_FOUND) => Ok(StateVolume::Empty),
            other => Err(Reason::new(&format!(
                "the state check exited with {}",
                other.map_or_else(|| "a signal".to_owned(), |code| code.to_string())
            ))),
        }
    }
}
