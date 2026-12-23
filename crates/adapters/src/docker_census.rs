//! The Engine API adapter of the [`Inventory`] port: lists the containers of a Compose project
//! with their image, state and configuration hash.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::{
    Census, Clock, ConfigHash, Container, ExitCode, Inventory, Reason, ServiceState,
};
use aegis_domain::{ImageRef, ProjectName, ServiceName};
use bollard::models::ContainerInspectResponse;

use crate::engine::{self, Engine, Filter, Inspected};
use crate::tokio_runtime::TokioClock;

/// How long one call of the probe may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// The label of the configuration hash Compose made a container with.
const HASH_LABEL: &str = "com.docker.compose.config-hash";

/// Lists the containers of a project with the local Docker daemon, rootless or rootful: the socket
/// comes from `DOCKER_HOST`.
#[derive(Debug, Clone)]
pub struct DockerCensus<Time = TokioClock> {
    engine: Engine<Time>,
}

impl Default for DockerCensus {
    fn default() -> Self {
        Self {
            engine: Engine::from_environment(),
        }
    }
}

impl DockerCensus {
    /// A census of the daemon listening on the unix socket at `socket`.
    #[must_use]
    pub fn with_socket<Socket: Into<PathBuf>>(socket: Socket) -> Self {
        Self {
            engine: Engine::listening_on(socket),
        }
    }
}

impl<Time> DockerCensus<Time> {
    /// The same census, with `clock` deciding when a call has taken too long.
    #[must_use]
    pub fn with_clock<Other>(self, clock: Other) -> DockerCensus<Other> {
        DockerCensus {
            engine: self.engine.with_clock(clock),
        }
    }
}

impl<Time: Clock + Sync> Inventory for DockerCensus<Time> {
    async fn census(&self, project: &ProjectName) -> Result<Census, Reason> {
        let filter = Filter::project(project).including_stopped();
        let described = self.engine.described(&filter, PROBE_TIMEOUT).await?;
        Ok(Census::new(
            described.iter().filter_map(container).collect(),
        ))
    }
}

/// The container a description stands for, or `None` when it belongs to no valid service.
fn container(described: &ContainerInspectResponse) -> Option<Container> {
    let service = Inspected::label(described, engine::SERVICE_LABEL);
    let service = ServiceName::new(service).ok()?;
    let state = state_of(
        &Inspected::status(described),
        Inspected::exit_code(described),
    );
    let made = Container::new(service, state);
    let made = match ImageRef::new(Inspected::image(described)) {
        Ok(image) => made.from_image(image),
        Err(_) => made,
    };
    Some(
        match ConfigHash::new(Inspected::label(described, HASH_LABEL)) {
            Ok(hash) => made.hashed(hash),
            Err(_) => made,
        },
    )
}

fn state_of(status: &str, exit: i32) -> ServiceState {
    match status {
        "running" => ServiceState::Running,
        "created" => ServiceState::Created,
        "exited" => ServiceState::Exited(ExitCode::new(exit)),
        "dead" => ServiceState::Dead,
        "restarting" => ServiceState::Restarting,
        "paused" => ServiceState::Paused,
        _ => ServiceState::Other,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn described(value: Value) -> ContainerInspectResponse {
        serde_json::from_value(value).unwrap()
    }

    fn web(labels: &Value) -> ContainerInspectResponse {
        described(json!({
            "Config": { "Image": "nginx:1", "Labels": labels },
            "State": { "Status": "running", "ExitCode": 0 },
        }))
    }

    #[test]
    fn a_container_becomes_one_with_its_image_and_hash() {
        let labels = json!({
            "com.docker.compose.service": "web",
            "com.docker.compose.config-hash": "abc123",
        });
        let found = container(&web(&labels)).unwrap();
        let wanted = Container::new(ServiceName::new("web").unwrap(), ServiceState::Running)
            .from_image(ImageRef::new("nginx:1").unwrap())
            .hashed(ConfigHash::new("abc123").unwrap());
        assert_eq!(found, wanted);
    }

    #[test]
    fn a_container_without_a_service_label_is_dropped() {
        assert_eq!(container(&web(&json!({}))), None);
    }

    #[test]
    fn a_container_without_a_hash_label_has_none() {
        let labels = json!({ "com.docker.compose.service": "db" });
        assert_eq!(container(&web(&labels)).unwrap().hash(), None);
    }
}
