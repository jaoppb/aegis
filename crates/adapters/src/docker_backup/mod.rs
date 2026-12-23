//! The Docker adapter of the [`BackupDocker`] port: Compose stops and starts a stack, and the
//! Engine API does the rest.
//!
//! A volume is copied by a throw-away container with no network that mounts the volume read-only
//! and the backup folder, and pipes `tar` through `age`. Only the exit status of a command is ever
//! reported: its output can hold the data of the volume, so it is never read into a message.

use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_application::{
    ArchiveJob, BackupDocker, Clock, Execute, ProcessRequest, Program, Reason, Surroundings,
};
use aegis_domain::{ArgWord, PreCommand, ProjectName, ServiceName};
use bollard::models::ContainerSummary;

use crate::cli;
use crate::compose_program::compose_program_or_name;
use crate::engine::{self, Engine, Exec, Filter, Throwaway};
use crate::tokio_runtime::{TokioClock, TokioRunner};

mod restore;

/// How long a stop, a start or a pre-command may take.
const CONTROL_TIMEOUT: Duration = Duration::from_mins(5);

/// How long the copy of one volume may take, which includes pulling the image.
const ARCHIVE_TIMEOUT: Duration = Duration::from_hours(4);

/// Where the volume and the backup folder are mounted in the container.
const DATA_MOUNT: &str = "/data";
const OUT_MOUNT: &str = "/out";

/// The script of the container: the archive of the volume, encrypted, to the file `age` is told
/// about by the arguments after it, the first of which are `-o` and that file. A failure of `tar`
/// fails the script.
///
/// The container runs as root, to read every file of the volume, but the agent may not: the new
/// archive and any older one in the folder are handed to the owner of the folder, which the agent
/// made. A rootless daemon shows that owner as root, so there is nothing to change. A file that
/// cannot be handed over fails the script.
const SCRIPT: &str = "umask 077; set -eu -o pipefail; tar -C /data -cf - . | age \"$@\"; \
owner=$(stat -c %u:%g /out); \
for file in \"$2\" /out/*.tar.age; do \
[ -e \"$file\" ] || continue; \
[ \"$(stat -c %u:%g \"$file\")\" = \"$owner\" ] || chown -h \"$owner\" \"$file\"; \
done";

/// The label of a container's place among those of its service.
const NUMBER_LABEL: &str = "com.docker.compose.container-number";

/// The compose program and what runs it.
#[derive(Debug, Clone)]
struct Compose<Run> {
    program: String,
    runner: Run,
}

/// Runs the backup commands with the local Docker daemon, rootless or rootful: the socket comes
/// from `DOCKER_HOST`.
#[derive(Debug, Clone)]
pub struct DockerBackup<Run = TokioRunner, Time = TokioClock> {
    compose: Compose<Run>,
    engine: Engine<Time>,
    image: Option<String>,
}

impl Default for DockerBackup {
    fn default() -> Self {
        Self::with_program(compose_program_or_name())
    }
}

impl DockerBackup {
    /// A backup that runs the `program` executable for Compose.
    #[must_use]
    pub fn with_program<Name: Into<String>>(program: Name) -> Self {
        Self::with_runner(program, TokioRunner::default())
    }
}

impl<Run> DockerBackup<Run> {
    /// A backup that runs the `program` executable with `runner` for Compose.
    #[must_use]
    pub fn with_runner<Name: Into<String>>(program: Name, runner: Run) -> Self {
        Self {
            compose: Compose {
                program: program.into(),
                runner,
            },
            engine: Engine::from_environment(),
            image: None,
        }
    }

    /// The same backup on the daemon listening on the unix socket at `socket`.
    #[must_use]
    pub fn on_socket<Socket: Into<PathBuf>>(self, socket: Socket) -> Self {
        Self {
            engine: Engine::listening_on(socket),
            ..self
        }
    }

    /// The same backup that copies volumes in a container of `image`, which needs `sh`, `tar`,
    /// `age`, `stat` and `chown`.
    #[must_use]
    pub fn with_image<Name: Into<String>>(self, image: Name) -> Self {
        Self {
            image: Some(image.into()),
            ..self
        }
    }

    /// The same backup with the image from the environment, when there is one.
    #[must_use]
    pub fn with_image_from(self, image: Option<String>) -> Self {
        Self { image, ..self }
    }
}

impl<Run: Execute, Time: Clock + Sync> DockerBackup<Run, Time> {
    async fn compose(&self, project: &ProjectName, verb: &str) -> Result<(), Reason> {
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        let request = ProcessRequest::new(Program::new(&self.compose.program), surroundings);
        let request = request.arguments(["-p", project.as_str(), verb]);
        let output = self
            .compose
            .runner
            .execute(&request, CONTROL_TIMEOUT)
            .await?;
        cli::succeeded(&output, "docker-compose")
    }

    /// The container of `service` with the lowest number among the running ones.
    async fn serving(
        &self,
        project: &ProjectName,
        service: &ServiceName,
    ) -> Result<String, Reason> {
        let label = format!("{}={service}", engine::SERVICE_LABEL);
        let filter = Filter::project(project).matching("label", label);
        let mut listed = self.engine.list(&filter, CONTROL_TIMEOUT).await?;
        listed.sort_by_key(number_of);
        let found = listed.into_iter().find_map(|summary| summary.id);
        found.ok_or_else(|| Reason::new(&format!("`{service}` has no running container")))
    }

    /// Whether the volume exists, because a mount would create an empty one.
    async fn require(&self, volume: &str) -> Result<(), Reason> {
        let found = self.engine.has_volume(volume, CONTROL_TIMEOUT).await;
        let exists = found.is_ok_and(|exists| exists);
        let missing = || Reason::new(&format!("the volume `{volume}` does not exist"));
        exists.then_some(()).ok_or_else(missing)
    }

    /// Run `job`, whose command must succeed; what it wrote is never reported.
    async fn succeed(&self, job: &Throwaway) -> Result<(), Reason> {
        let finished = self.engine.run(job, ARCHIVE_TIMEOUT).await?;
        exited_zero(finished.code())
    }
}

/// The place of a container among those of its service.
fn number_of(summary: &ContainerSummary) -> Option<u32> {
    let labels = summary.labels.as_ref();
    let number = labels.and_then(|labels| labels.get(NUMBER_LABEL));
    number.and_then(|number| number.parse().ok())
}

/// A [`Reason`] naming the exit code `code` unless it is zero.
fn exited_zero(code: i64) -> Result<(), Reason> {
    let failed = || Reason::new(&format!("the command exited with {code}"));
    (code == 0).then_some(()).ok_or_else(failed)
}

impl<Run: Execute + Sync, Time: Clock + Sync> BackupDocker for DockerBackup<Run, Time> {
    async fn run_pre_command(
        &self,
        project: &ProjectName,
        command: &PreCommand,
    ) -> Result<(), Reason> {
        let container = self.serving(project, command.service()).await?;
        let words = command.argv().iter().map(ArgWord::as_str);
        let exec = Exec::new(container, words.map(str::to_owned).collect());
        let code = self.engine.execute(&exec, CONTROL_TIMEOUT).await?;
        exited_zero(code)
    }

    async fn stop(&self, project: &ProjectName) -> Result<(), Reason> {
        self.compose(project, "stop").await
    }

    async fn start(&self, project: &ProjectName) -> Result<(), Reason> {
        self.compose(project, "start").await
    }

    async fn archive(&self, job: &ArchiveJob) -> Result<(), Reason> {
        let image = self
            .image
            .as_deref()
            .ok_or_else(|| Reason::new(&"AEGIS_BACKUP_IMAGE is not set"))?;
        self.require(&volume_of(job)).await?;
        self.succeed(&copy_job(job, image)?).await
    }
}

/// The Docker name of the volume of a job: the compose project and the volume.
fn volume_of(job: &ArchiveJob) -> String {
    let source = job.source();
    format!("{}_{}", source.project(), source.volume())
}

/// The container of the copy: the volume read-only, the folder of the file, and the keys as
/// arguments of `age`.
fn copy_job(job: &ArchiveJob, image: &str) -> Result<Throwaway, Reason> {
    let output = Path::new(job.output().as_str());
    let folder = output.parent().and_then(Path::to_str);
    let file = output.file_name().and_then(std::ffi::OsStr::to_str);
    let (Some(folder), Some(file)) = (folder, file) else {
        return Err(Reason::new(&"the archive has no folder or no file name"));
    };
    let target = format!("{OUT_MOUNT}/{file}");
    let keys = job.recipients().iter().flat_map(|key| ["-r", key.as_str()]);
    Ok(Throwaway::new(image, "sh")
        .binding(format!("{}:{DATA_MOUNT}:ro", volume_of(job)))
        .binding(format!("{folder}:{OUT_MOUNT}"))
        .arguments(["-c", SCRIPT, "sh", "-o", &target])
        .arguments(keys))
}
