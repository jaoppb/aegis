//! The `docker` CLI adapter of the [`Containers`] port: reads the images and the health of the
//! containers of a Compose project and pins the images of a stack back after a failed upgrade.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::{
    Applied, Containers, DeployRequest, Execute, ExitCode, Health, ImageReference, Images,
    Interruptions, ProcessRequest, Program, Reason, ServiceImage, ServiceState, ServiceStates,
    ServiceStatus, ServiceStatuses, Surroundings,
};
use aegis_domain::{CommitSha, ProjectName, ServiceName};

use crate::COMPOSE_FILE;
use crate::cli;
use crate::markers::Markers;
use crate::tokio_runtime::TokioRunner;

/// How long one `docker` call may take.
const DOCKER_TIMEOUT: Duration = Duration::from_mins(5);

/// What `docker inspect` prints for each container, one line each.
const FORMAT: &str = "{{index .Config.Labels \"com.docker.compose.service\"}}|{{.Config.Image}}|{{.State.Status}}|{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}|{{.State.ExitCode}}";

/// Inspects and repairs the containers of a project with the local Docker daemon, rootless or
/// rootful: the socket comes from the inherited `DOCKER_HOST`.
#[derive(Debug, Clone)]
pub struct DockerContainers<Run = TokioRunner> {
    program: String,
    checkout: PathBuf,
    runner: Run,
    markers: Option<Markers>,
}

impl DockerContainers {
    /// Containers of the stacks of the checkout at `checkout`, with `docker` from the `PATH`.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(checkout: Directory) -> Self {
        Self::with_runner("docker", checkout, TokioRunner::default())
    }
}

impl<Run> DockerContainers<Run> {
    /// Containers of the stacks of the checkout at `checkout`, with the `program` executable run
    /// by `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>, Directory: Into<PathBuf>>(
        program: Name,
        checkout: Directory,
        runner: Run,
    ) -> Self {
        Self {
            program: program.into(),
            checkout: checkout.into(),
            runner,
            markers: None,
        }
    }

    /// The same containers whose stacks are also behind when the commit `markers` record as
    /// applied is not the desired one.
    #[must_use]
    pub fn with_markers(mut self, markers: Markers) -> Self {
        self.markers = Some(markers);
        self
    }

    fn process(&self) -> ProcessRequest {
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        ProcessRequest::new(Program::new(&self.program), surroundings)
    }
}

impl<Run: Execute> DockerContainers<Run> {
    async fn docker(&self, request: &ProcessRequest) -> Result<String, Reason> {
        let output = self.runner.execute(request, DOCKER_TIMEOUT).await?;
        cli::succeeded(&output, "docker")?;
        Ok(String::from_utf8_lossy(output.stdout()).into_owned())
    }

    async fn inspected(&self, project: &ProjectName) -> Result<Vec<Member>, Reason> {
        let label = format!("label=com.docker.compose.project={project}");
        let listed = self
            .process()
            .arguments(["ps", "-a", "-q", "--filter", &label]);
        let printed = self.docker(&listed).await?;
        let identifiers: Vec<&str> = printed.split_whitespace().collect();
        match identifiers.as_slice() {
            [] => Ok(Vec::new()),
            _ => self.inspect(&identifiers).await,
        }
    }

    async fn inspect(&self, identifiers: &[&str]) -> Result<Vec<Member>, Reason> {
        let inspect = self.process().arguments(["inspect", "--format", FORMAT]);
        let lines = self
            .docker(&inspect.arguments(identifiers.iter().copied()))
            .await?;
        Ok(lines.lines().filter_map(Member::parse).collect())
    }
}

impl<Run: Execute> Containers for DockerContainers<Run> {
    async fn images(&self, project: &ProjectName) -> Result<Images, Reason> {
        let members = self.inspected(project).await?;
        Ok(members.iter().filter_map(Member::image).collect())
    }

    async fn health(&self, project: &ProjectName) -> Result<Health, Reason> {
        let members = self.inspected(project).await?;
        Ok(health_of(&members))
    }

    async fn pin(&self, request: &DeployRequest, images: &Images) -> Result<(), Reason> {
        let directory = self.checkout.join(request.target().directory().as_str());
        let project = request.target().project().to_string();
        let arguments = ["compose", "-p", &project, "-f", COMPOSE_FILE];
        let process = self.process().in_directory(directory).arguments(arguments);
        let process = process.arguments(["-f", "-", "up", "-d"]);
        self.docker(&process.input(pinned(images))).await.map(drop)
    }
}

impl<Run: Execute> ServiceStates for DockerContainers<Run> {
    async fn states(&self, project: &ProjectName) -> Result<ServiceStatuses, Reason> {
        let members = self.inspected(project).await?;
        Ok(members.iter().filter_map(Member::status).collect())
    }
}

impl<Run: Execute> Interruptions for DockerContainers<Run> {
    async fn applied(&self, project: &ProjectName, commit: &CommitSha) -> Result<Applied, Reason> {
        let members = self.inspected(project).await?;
        let cut = applied_of(&members);
        let running = cut == Applied::Complete && !members.is_empty();
        let markers = self.markers.as_ref().filter(|_| running);
        Ok(behind(markers, project, commit).await.unwrap_or(cut))
    }
}

/// [`Applied::Behind`] when the commit recorded as applied for `project` is not `commit`, and
/// `commit` was not rolled back already. An unknown record, or no `markers`, is not behind.
async fn behind(
    markers: Option<&Markers>,
    project: &ProjectName,
    commit: &CommitSha,
) -> Option<Applied> {
    let markers = markers?;
    let recorded = markers.applied(project).await?;
    let held = markers.read(project).await;
    let rolled_back = held.is_some_and(|marker| marker.commit() == commit);
    (recorded != *commit && !rolled_back).then_some(Applied::Behind)
}

/// Whether a container is left half made (`created`) or stopped (`exited`, `dead`), the marks an
/// interrupted `docker compose up` leaves behind.
fn applied_of(members: &[Member]) -> Applied {
    let cut = ["created", "exited", "dead"];
    if members
        .iter()
        .any(|member| cut.contains(&member.condition.status.as_str()))
    {
        return Applied::Interrupted;
    }
    Applied::Complete
}

/// The override that puts every service on its recorded image.
#[must_use]
pub fn pinned(images: &Images) -> String {
    let entry = |pinned: &ServiceImage| {
        let image = pinned.image().as_str();
        format!("  {}:\n    image: \"{image}\"\n", pinned.service())
    };
    let entries = images.as_slice().iter().map(entry);
    format!("services:\n{}", entries.collect::<String>())
}

/// One container of the project, as `docker inspect` describes it.
struct Member {
    service: String,
    image: String,
    condition: Condition,
    health: String,
}

/// The `State` of a container: its status word and the exit code of its last run.
struct Condition {
    status: String,
    exit: i32,
}

impl Member {
    /// The container a line describes, or `None` when the line is malformed.
    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.split('|').collect();
        let [service, image, status, health, exit] = <[&str; 5]>::try_from(fields).ok()?;
        Some(Self {
            service: service.to_owned(),
            image: image.to_owned(),
            condition: Condition {
                status: status.to_owned(),
                exit: exit.parse().ok()?,
            },
            health: health.to_owned(),
        })
    }

    /// The service and the state of its container.
    fn status(&self) -> Option<ServiceStatus> {
        let service = ServiceName::new(&self.service).ok()?;
        let state = match self.condition.status.as_str() {
            "running" => ServiceState::Running,
            "created" => ServiceState::Created,
            "exited" => ServiceState::Exited(ExitCode::new(self.condition.exit)),
            "dead" => ServiceState::Dead,
            "restarting" => ServiceState::Restarting,
            "paused" => ServiceState::Paused,
            _ => ServiceState::Other,
        };
        Some(ServiceStatus::new(service, state))
    }

    fn image(&self) -> Option<ServiceImage> {
        let service = ServiceName::new(&self.service).ok()?;
        Some(ServiceImage::new(service, ImageReference::new(&self.image)))
    }
}

/// How healthy one container is.
fn member_health(member: &Member) -> Health {
    let broken = [
        "created",
        "restarting",
        "exited",
        "dead",
        "removing",
        "paused",
    ];
    let name = member.service.as_str();
    if broken.contains(&member.condition.status.as_str()) || member.health == "unhealthy" {
        return Health::Failed(Reason::new(&format!(
            "{name} is {}",
            member.condition.status
        )));
    }
    let settled = member.condition.status == "running"
        && matches!(member.health.as_str(), "none" | "healthy");
    if settled {
        Health::Healthy
    } else {
        Health::Pending
    }
}

/// The health of the project: failed when one container failed, pending while one is still
/// starting, and not healthy at all when there is no container.
fn health_of(members: &[Member]) -> Health {
    let each: Vec<Health> = members.iter().map(member_health).collect();
    let failed = each
        .iter()
        .find(|health| matches!(health, Health::Failed(_)));
    let pending = each.contains(&Health::Pending);
    match (failed, pending, each.is_empty()) {
        (Some(failed), _, _) => failed.clone(),
        (None, _, true) => Health::Failed(Reason::new(&"the project has no containers")),
        (None, true, false) => Health::Pending,
        (None, false, false) => Health::Healthy,
    }
}
