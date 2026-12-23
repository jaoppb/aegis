//! The Docker adapter of the [`Containers`] port: reads the images and the health of the
//! containers of a Compose project through the Engine API, and pins the images of a stack back
//! with Compose after a failed upgrade.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::{
    Applied, Clock, Containers, DeployRequest, Execute, ExitCode, Health, ImageReference, Images,
    Interruptions, ProcessRequest, Program, Reason, ServiceImage, ServiceState, ServiceStates,
    ServiceStatus, ServiceStatuses, Surroundings,
};
use aegis_domain::{CommitSha, ProjectName, ServiceName};
use bollard::models::ContainerInspectResponse;

use crate::COMPOSE_FILE;
use crate::cli;
use crate::compose_program::compose_program_or_name;
use crate::engine::{self, Engine, Filter, Inspected};
use crate::markers::Markers;
use crate::tokio_runtime::{TokioClock, TokioRunner};

/// How long one Docker call may take.
const DOCKER_TIMEOUT: Duration = Duration::from_mins(5);

/// The compose program and what runs it.
#[derive(Debug, Clone)]
struct Compose<Run> {
    program: String,
    runner: Run,
}

/// Inspects and repairs the containers of a project with the local Docker daemon, rootless or
/// rootful: the socket comes from `DOCKER_HOST`.
#[derive(Debug, Clone)]
pub struct DockerContainers<Run = TokioRunner, Time = TokioClock> {
    checkout: PathBuf,
    compose: Compose<Run>,
    engine: Engine<Time>,
    markers: Option<Markers>,
}

impl DockerContainers {
    /// Containers of the stacks of the checkout at `checkout`, with the `docker-compose` of this
    /// host.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(checkout: Directory) -> Self {
        Self::with_runner(compose_program_or_name(), checkout, TokioRunner::default())
    }
}

impl<Run> DockerContainers<Run> {
    /// Containers of the stacks of the checkout at `checkout`, with the `program` executable run
    /// by `runner` for Compose.
    #[must_use]
    pub fn with_runner<Name: Into<String>, Directory: Into<PathBuf>>(
        program: Name,
        checkout: Directory,
        runner: Run,
    ) -> Self {
        Self {
            checkout: checkout.into(),
            compose: Compose {
                program: program.into(),
                runner,
            },
            engine: Engine::from_environment(),
            markers: None,
        }
    }

    /// The same containers, read from the daemon listening on the unix socket at `socket`.
    #[must_use]
    pub fn on_socket<Socket: Into<PathBuf>>(self, socket: Socket) -> Self {
        Self {
            engine: Engine::listening_on(socket),
            ..self
        }
    }
}

impl<Run, Time> DockerContainers<Run, Time> {
    /// The same containers whose stacks are also behind when the commit `markers` record as
    /// applied is not the desired one.
    #[must_use]
    pub fn with_markers(mut self, markers: Markers) -> Self {
        self.markers = Some(markers);
        self
    }
}

impl<Run: Execute, Time: Clock + Sync> DockerContainers<Run, Time> {
    async fn inspected(&self, project: &ProjectName) -> Result<Vec<Member>, Reason> {
        let filter = Filter::project(project).including_stopped();
        let described = self.engine.described(&filter, DOCKER_TIMEOUT).await?;
        Ok(described.iter().map(Member::read_from).collect())
    }
}

impl<Run: Execute, Time: Clock + Sync> Containers for DockerContainers<Run, Time> {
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
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        let process = ProcessRequest::new(Program::new(&self.compose.program), surroundings);
        let arguments = ["-p", &project, "-f", COMPOSE_FILE];
        let process = process.in_directory(directory).arguments(arguments);
        let process = process.arguments(["-f", "-", "up", "-d"]);
        let process = process.input(pinned(images));
        let output = self
            .compose
            .runner
            .execute(&process, DOCKER_TIMEOUT)
            .await?;
        cli::succeeded(&output, "docker-compose")
    }
}

impl<Run: Execute, Time: Clock + Sync> ServiceStates for DockerContainers<Run, Time> {
    async fn states(&self, project: &ProjectName) -> Result<ServiceStatuses, Reason> {
        let members = self.inspected(project).await?;
        Ok(members.iter().filter_map(Member::status).collect())
    }
}

impl<Run: Execute, Time: Clock + Sync> Interruptions for DockerContainers<Run, Time> {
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

/// One container of the project, as the daemon describes it.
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
    fn read_from(described: &ContainerInspectResponse) -> Self {
        Self {
            service: Inspected::label(described, engine::SERVICE_LABEL).to_owned(),
            image: Inspected::image(described).to_owned(),
            condition: Condition {
                status: Inspected::status(described),
                exit: Inspected::exit_code(described),
            },
            health: Inspected::health(described),
        }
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
