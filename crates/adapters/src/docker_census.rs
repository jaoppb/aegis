//! The `docker` CLI adapter of the [`Inventory`] port: lists the containers of a Compose project
//! with their image, state and configuration hash.

use std::time::Duration;

use aegis_application::{
    Census, ConfigHash, Container, Execute, ExitCode, Inventory, ProcessRequest, Program, Reason,
    ServiceState, Surroundings,
};
use aegis_domain::{ImageRef, ProjectName, ServiceName};

use crate::cli;
use crate::tokio_runtime::TokioRunner;

/// How long one `docker` call of the probe may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// What `docker inspect` prints for each container, one line each.
const FORMAT: &str = "{{index .Config.Labels \"com.docker.compose.service\"}}|{{.Config.Image}}|{{.State.Status}}|{{.State.ExitCode}}|{{index .Config.Labels \"com.docker.compose.config-hash\"}}";

/// Lists the containers of a project with the local Docker daemon, rootless or rootful: the socket
/// comes from the inherited `DOCKER_HOST`.
#[derive(Debug, Clone)]
pub struct DockerCensus<Run = TokioRunner> {
    program: String,
    runner: Run,
}

impl Default for DockerCensus {
    fn default() -> Self {
        Self::with_runner("docker", TokioRunner::default())
    }
}

impl<Run> DockerCensus<Run> {
    /// A census that runs the `program` executable with `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>>(program: Name, runner: Run) -> Self {
        Self {
            program: program.into(),
            runner,
        }
    }

    fn process(&self) -> ProcessRequest {
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        ProcessRequest::new(Program::new(&self.program), surroundings)
    }
}

impl<Run: Execute> DockerCensus<Run> {
    async fn docker(&self, request: &ProcessRequest) -> Result<String, Reason> {
        let output = self.runner.execute(request, PROBE_TIMEOUT).await?;
        cli::succeeded(&output, "docker")?;
        Ok(String::from_utf8_lossy(output.stdout()).into_owned())
    }
}

impl<Run: Execute> Inventory for DockerCensus<Run> {
    async fn census(&self, project: &ProjectName) -> Result<Census, Reason> {
        let label = format!("label=com.docker.compose.project={project}");
        let listed = self
            .process()
            .arguments(["ps", "-a", "-q", "--filter", &label]);
        let printed = self.docker(&listed).await?;
        let identifiers: Vec<&str> = printed.split_whitespace().collect();
        match identifiers.as_slice() {
            [] => Ok(Census::default()),
            _ => self.inspect(&identifiers).await,
        }
    }
}

impl<Run: Execute> DockerCensus<Run> {
    async fn inspect(&self, identifiers: &[&str]) -> Result<Census, Reason> {
        let inspect = self.process().arguments(["inspect", "--format", FORMAT]);
        let lines = self
            .docker(&inspect.arguments(identifiers.iter().copied()))
            .await?;
        Ok(Census::new(lines.lines().filter_map(container).collect()))
    }
}

/// The container a line of the inspect format describes, or `None` when it is malformed.
fn container(line: &str) -> Option<Container> {
    let fields: Vec<&str> = line.split('|').collect();
    let [service, image, status, exit, hash] = <[&str; 5]>::try_from(fields).ok()?;
    let service = ServiceName::new(service).ok()?;
    let state = state_of(status, exit.parse().ok()?);
    let made = Container::new(service, state);
    let made = match ImageRef::new(image) {
        Ok(image) => made.from_image(image),
        Err(_) => made,
    };
    Some(match ConfigHash::new(hash) {
        Ok(hash) => made.hashed(hash),
        Err(_) => made,
    })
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
    use super::*;

    #[test]
    fn a_line_becomes_a_container_with_its_image_and_hash() {
        let line = "web|nginx:1|running|0|abc123";
        let found = container(line).unwrap();
        let wanted = Container::new(ServiceName::new("web").unwrap(), ServiceState::Running)
            .from_image(ImageRef::new("nginx:1").unwrap())
            .hashed(ConfigHash::new("abc123").unwrap());
        assert_eq!(found, wanted);
    }

    #[test]
    fn a_line_with_the_wrong_number_of_fields_is_dropped() {
        assert_eq!(container("web|nginx:1|running"), None);
    }

    #[test]
    fn a_container_without_a_hash_label_has_none() {
        let found = container("db|pg:16|exited|1|").unwrap();
        assert_eq!(found.hash(), None);
    }
}
