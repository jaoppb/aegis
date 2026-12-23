//! The Engine API adapter of the [`StateProbe`] port: looks for the node identity in a sidecar
//! state volume of a project.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::{
    Clock, Reason, STATE_DIRECTORY, STATE_FILE, StateLocation, StateProbe, StateVolume,
};

use crate::engine::{Engine, Throwaway};
use crate::tokio_runtime::TokioClock;

/// How long the probe may take; it may have to pull the sidecar image first.
const PROBE_TIMEOUT: Duration = Duration::from_mins(5);

/// What `test -s` exits with when the file is missing or empty.
const NOT_FOUND: i64 = 1;

/// Inspects the state volume with a throw-away container, rootless or rootful: the socket comes
/// from `DOCKER_HOST`. The container has no network and mounts the volume read-only.
#[derive(Debug, Clone)]
pub struct DockerStateProbe<Time = TokioClock> {
    engine: Engine<Time>,
}

impl Default for DockerStateProbe {
    fn default() -> Self {
        Self {
            engine: Engine::from_environment(),
        }
    }
}

impl DockerStateProbe {
    /// A probe of the daemon listening on the unix socket at `socket`.
    #[must_use]
    pub fn with_socket<Socket: Into<PathBuf>>(socket: Socket) -> Self {
        Self {
            engine: Engine::listening_on(socket),
        }
    }
}

impl<Time> DockerStateProbe<Time> {
    /// The same probe, with `clock` deciding when a call has taken too long.
    #[must_use]
    pub fn with_clock<Other>(self, clock: Other) -> DockerStateProbe<Other> {
        DockerStateProbe {
            engine: self.engine.with_clock(clock),
        }
    }
}

/// The `test -s` of the state file in the volume of `location`, mounted read-only.
fn job(location: &StateLocation) -> Throwaway {
    let (project, volume) = (location.project(), location.volume());
    let file = format!("{STATE_DIRECTORY}/{STATE_FILE}");
    Throwaway::new(location.images().tailscale(), "test")
        .binding(format!("{project}_{volume}:{STATE_DIRECTORY}:ro"))
        .arguments(["-s", &file])
}

impl<Time: Clock + Sync> StateProbe for DockerStateProbe<Time> {
    async fn probe(&self, location: &StateLocation) -> Result<StateVolume, Reason> {
        let finished = self.engine.run(&job(location), PROBE_TIMEOUT).await?;
        match finished.code() {
            0 => Ok(StateVolume::Populated),
            NOT_FOUND => Ok(StateVolume::Empty),
            other => Err(Reason::new(&format!("the state check exited with {other}"))),
        }
    }
}
