//! The `docker` CLI adapter of the [`Hosting`] port: finds the container the agent runs in and
//! starts the detached helper that upgrades the agent's own stack.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::{
    DeployRequest, Execute, Hosting, ProcessRequest, Program, Reason, Surroundings,
};
use aegis_domain::ProjectName;

use crate::cli;
use crate::markers::Markers;
use crate::tokio_runtime::TokioRunner;

/// How long one `docker` call may take; starting the helper may pull nothing, the image is local.
const DOCKER_TIMEOUT: Duration = Duration::from_mins(2);

/// Where Docker bind-mounts the container's `hostname` file, and so tells the container its id.
const MOUNTINFO: &str = "/proc/self/mountinfo";

/// The Compose service the install render gives the agent (`render.rs`).
const AGENT_SERVICE: &str = "agent";

/// The length of a full container id.
const IDENTIFIER_LENGTH: usize = 64;

/// What `docker inspect` prints for the agent's container: its project and its image.
const FORMAT: &str = "{{index .Config.Labels \"com.docker.compose.project\"}}|{{.Config.Image}}";

/// The checkout the helper upgrades and the markers it writes.
#[derive(Debug, Clone)]
struct Files {
    checkout: PathBuf,
    markers: Markers,
}

/// Starts the helper in the local Docker daemon.
///
/// The daemon is rootless or rootful: the socket comes from the inherited `DOCKER_HOST`. The helper runs the agent's own image with the agent's volumes, so it
/// sees the same checkout and the same Docker socket.
#[derive(Debug, Clone)]
pub struct DockerHosting<Run = TokioRunner> {
    program: String,
    files: Files,
    runner: Run,
    mountinfo: PathBuf,
}

impl DockerHosting {
    /// Hosting for an agent whose checkout is at `checkout`, with `docker` from the `PATH`.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(checkout: Directory) -> Self {
        Self::with_runner("docker", checkout, TokioRunner::default())
    }
}

impl<Run> DockerHosting<Run> {
    /// Hosting for an agent whose checkout is at `checkout`, with the `program` executable run by
    /// `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>, Directory: Into<PathBuf>>(
        program: Name,
        checkout: Directory,
        runner: Run,
    ) -> Self {
        let checkout = checkout.into();
        Self {
            program: program.into(),
            files: Files {
                markers: Markers::beside(&checkout),
                checkout,
            },
            runner,
            mountinfo: PathBuf::from(MOUNTINFO),
        }
    }

    /// The same hosting whose helper keeps its markers in `state`.
    #[must_use]
    pub fn with_state<Directory: Into<PathBuf>>(mut self, state: Directory) -> Self {
        self.files.markers = self.files.markers.with_state(state);
        self
    }

    /// Read the mounts of the agent's process from `path` instead of `/proc/self/mountinfo`.
    #[must_use]
    pub fn reading_mounts<Path: Into<PathBuf>>(mut self, path: Path) -> Self {
        self.mountinfo = path.into();
        self
    }

    fn process(&self) -> ProcessRequest {
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        ProcessRequest::new(Program::new(&self.program), surroundings)
    }
}

impl<Run: Execute> DockerHosting<Run> {
    async fn docker(&self, request: &ProcessRequest) -> Result<String, Reason> {
        let output = self.runner.execute(request, DOCKER_TIMEOUT).await?;
        cli::succeeded(&output, "docker")?;
        Ok(String::from_utf8_lossy(output.stdout()).into_owned())
    }

    /// The agent's own container, or `None` when it does not run in one.
    ///
    /// Behind `network_mode: service:` the `hostname` file is the sidecar's, so it names only the
    /// Compose project; the agent is that project's `agent` service.
    async fn own(&self) -> Result<Option<Own>, Reason> {
        match self.shared().await? {
            None => Ok(None),
            Some(shared) => self.agent_in(&shared.project).await.map(Some),
        }
    }

    /// The container whose `hostname` file the agent sees, which a sidecar may own.
    async fn shared(&self) -> Result<Option<Own>, Reason> {
        let mounts = tokio::fs::read_to_string(&self.mountinfo)
            .await
            .unwrap_or_default();
        match container_identifier(&mounts) {
            None => Ok(None),
            Some(identifier) => self.describe(identifier).await,
        }
    }

    async fn agent_in(&self, project: &str) -> Result<Own, Reason> {
        let agent = self.agent_of(project).await?;
        let missing = || Reason::new(&"the agent's container is not in its project");
        self.describe(&agent).await?.ok_or_else(missing)
    }

    /// The id of the `agent` service's container in `project`.
    async fn agent_of(&self, project: &str) -> Result<String, Reason> {
        let project = format!("label=com.docker.compose.project={project}");
        let service = format!("label=com.docker.compose.service={AGENT_SERVICE}");
        let arguments = ["ps", "-q", "--no-trunc", "--filter", &project];
        let listed = self
            .docker(
                &self
                    .process()
                    .arguments(arguments)
                    .arguments(["--filter", &service]),
            )
            .await?;
        let missing = || Reason::new(&"the agent's project has no running agent service");
        listed.lines().next().map(str::to_owned).ok_or_else(missing)
    }

    async fn describe(&self, identifier: &str) -> Result<Option<Own>, Reason> {
        let arguments = ["inspect", "--format", FORMAT, identifier];
        let printed = self.docker(&self.process().arguments(arguments)).await?;
        Ok(Own::parse(identifier, printed.trim()))
    }

    async fn running(&self, name: &str) -> Result<bool, Reason> {
        let filter = format!("name=^{name}$");
        let arguments = ["ps", "-a", "-q", "--filter", &filter];
        let listed = self.docker(&self.process().arguments(arguments)).await?;
        Ok(!listed.trim().is_empty())
    }

    async fn start(&self, own: &Own, request: &DeployRequest) -> Result<(), Reason> {
        let name = format!("aegis-handoff-{}", request.target().project());
        let start = self
            .process()
            .arguments(["run", "-d", "--rm", "--name", &name]);
        let start = start.arguments(forwarded());
        let start = start.arguments(["--volumes-from", &own.identifier, &own.image]);
        let start = start.arguments(handoff_arguments(request, &self.files));
        self.docker(&start).await.map(drop)
    }

    async fn already_running(&self, request: &DeployRequest) -> Result<bool, Reason> {
        let name = format!("aegis-handoff-{}", request.target().project());
        self.running(&name).await
    }
}

impl<Run: Execute> Hosting for DockerHosting<Run> {
    async fn project(&self) -> Result<Option<ProjectName>, Reason> {
        let own = self.own().await?;
        Ok(own.and_then(|own| ProjectName::parse(&own.project)))
    }

    async fn hand_off(&self, request: &DeployRequest) -> Result<(), Reason> {
        exposes_nothing(request)?;
        let missing = || Reason::new(&"the agent is not in a container");
        let own = self.own().await?.ok_or_else(missing)?;
        begin(self, &own, request).await
    }
}

/// Start the helper unless it already runs.
async fn begin<Run: Execute>(
    hosting: &DockerHosting<Run>,
    own: &Own,
    request: &DeployRequest,
) -> Result<(), Reason> {
    if hosting.already_running(request).await? {
        return Ok(());
    }
    hosting.start(own, request).await
}

/// An error when the stack exposes a node: the helper does not render the sidecar.
fn exposes_nothing(request: &DeployRequest) -> Result<(), Reason> {
    let exposed = request.target().exposure().is_some();
    let reason = "the agent's own stack cannot expose a node";
    (!exposed).then_some(()).ok_or_else(|| Reason::new(&reason))
}

/// The `-e NAME=value` arguments that give the helper the host values of the agent
/// (`AEGIS_HOST_*`) and its Docker socket, which a stack may name and Compose needs.
fn forwarded() -> Vec<String> {
    let wanted = |name: &String| name.starts_with("AEGIS_HOST_") || name == "DOCKER_HOST";
    let set = std::env::vars().filter(|(name, _)| wanted(name));
    set.flat_map(|(name, value)| ["-e".to_owned(), format!("{name}={value}")])
        .collect()
}

/// The arguments of the helper: `handoff --project <p> --directory <d> --commit <c> --checkout
/// <path> --state <path> [--built <service>]...`.
fn handoff_arguments(request: &DeployRequest, files: &Files) -> Vec<String> {
    let target = request.target();
    let mut arguments = vec!["handoff".to_owned()];
    let named = [
        ("--project", target.project().to_string()),
        ("--directory", target.directory().to_string()),
        ("--commit", request.commit().to_string()),
        ("--checkout", files.checkout.to_string_lossy().into_owned()),
        (
            "--state",
            files.markers.state().to_string_lossy().into_owned(),
        ),
    ];
    for (flag, value) in named {
        arguments.extend([flag.to_owned(), value]);
    }
    for service in request.built().as_slice() {
        arguments.extend(["--built".to_owned(), service.to_string()]);
    }
    arguments
}

/// The container the agent runs in.
struct Own {
    identifier: String,
    project: String,
    image: String,
}

impl Own {
    /// The container `identifier` that `printed` describes, or `None` when it is in no Compose
    /// project.
    fn parse(identifier: &str, printed: &str) -> Option<Self> {
        let (project, image) = printed.split_once('|')?;
        (!project.is_empty()).then(|| Self {
            identifier: identifier.to_owned(),
            project: project.to_owned(),
            image: image.to_owned(),
        })
    }
}

/// The id of the container whose `hostname` file `mounts` (the text of `/proc/self/mountinfo`)
/// lists.
fn container_identifier(mounts: &str) -> Option<&str> {
    let (_, after) = mounts.split_once("/containers/")?;
    let identifier = after.get(..IDENTIFIER_LENGTH)?;
    identifier
        .chars()
        .all(|each| each.is_ascii_hexdigit())
        .then_some(identifier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_container_id_is_read_from_the_hostname_mount() {
        let identifier = "a".repeat(64);
        let line = format!(
            "1 2 3:4 /var/lib/docker/containers/{identifier}/hostname /etc/hostname rw - ext4 /dev/sda rw"
        );
        assert_eq!(container_identifier(&line), Some(identifier.as_str()));
    }

    #[test]
    fn a_process_outside_a_container_has_no_container_id() {
        assert_eq!(
            container_identifier("1 2 3:4 / / rw - ext4 /dev/sda rw"),
            None
        );
    }

    #[test]
    fn a_container_outside_a_compose_project_is_not_the_agent_stack() {
        assert!(Own::parse("abc", "|image:1").is_none());
        assert!(Own::parse("abc", "demo|image:1").is_some());
    }
}
