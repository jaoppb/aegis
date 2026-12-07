//! The `docker` CLI adapter of the [`BackupDocker`] port.
//!
//! A volume is copied by a throw-away container with no network that mounts the volume read-only
//! and the backup folder, and pipes `tar` through `age`. Only the exit status of a command is ever
//! reported: its output can hold the data of the volume, so it is never read into a message.

use std::path::Path;
use std::time::Duration;

use aegis_application::{
    ArchiveJob, BackupDocker, Execute, ProcessRequest, Program, Reason, Surroundings,
};
use aegis_domain::{ArgWord, PreCommand, ProjectName};

use crate::cli;
use crate::tokio_runtime::TokioRunner;

mod restore;

/// How long a stop, a start or a pre-command may take.
const CONTROL_TIMEOUT: Duration = Duration::from_mins(5);

/// How long the copy of one volume may take, which includes pulling the image.
const ARCHIVE_TIMEOUT: Duration = Duration::from_hours(4);

/// Where the volume and the backup folder are mounted in the container.
const DATA_MOUNT: &str = "/data";
const OUT_MOUNT: &str = "/out";

/// The script of the container: the archive of the volume, encrypted, to the file `age` is told
/// about by the arguments after it. A failure of `tar` fails the script.
const SCRIPT: &str = "umask 077; set -eu -o pipefail; tar -C /data -cf - . | age \"$@\"";

/// Runs the backup commands with the local Docker daemon, rootless or rootful: the socket comes
/// from the inherited `DOCKER_HOST`.
#[derive(Debug, Clone)]
pub struct DockerBackup<Run = TokioRunner> {
    program: String,
    image: Option<String>,
    runner: Run,
}

impl Default for DockerBackup {
    fn default() -> Self {
        Self::with_program("docker")
    }
}

impl DockerBackup {
    /// A backup that runs the `program` executable.
    #[must_use]
    pub fn with_program<Name: Into<String>>(program: Name) -> Self {
        Self::with_runner(program, TokioRunner::default())
    }
}

impl<Run> DockerBackup<Run> {
    /// A backup that runs the `program` executable with `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>>(program: Name, runner: Run) -> Self {
        Self {
            program: program.into(),
            image: None,
            runner,
        }
    }

    /// The same backup that copies volumes in a container of `image`, which needs `sh`, `tar` and
    /// `age`.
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

    fn request(&self) -> ProcessRequest {
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        ProcessRequest::new(Program::new(&self.program), surroundings)
    }
}

impl<Run: Execute> DockerBackup<Run> {
    async fn run(&self, request: &ProcessRequest, limit: Duration) -> Result<(), Reason> {
        let output = self.runner.execute(request, limit).await?;
        cli::succeeded(&output, "docker")
    }

    async fn compose(&self, project: &ProjectName, rest: &[&str]) -> Result<(), Reason> {
        let request = self
            .request()
            .arguments(["compose", "-p", project.as_str()]);
        let request = request.arguments(rest.iter().copied());
        self.run(&request, CONTROL_TIMEOUT).await
    }

    /// Whether the volume exists, because `docker run -v` would create an empty one.
    async fn require(&self, volume: &str) -> Result<(), Reason> {
        let request = self.request().arguments(["volume", "inspect", volume]);
        let found = self.run(&request, CONTROL_TIMEOUT).await;
        found.map_err(|_| Reason::new(&format!("the volume `{volume}` does not exist")))
    }
}

impl<Run: Execute + Sync> BackupDocker for DockerBackup<Run> {
    async fn run_pre_command(
        &self,
        project: &ProjectName,
        command: &PreCommand,
    ) -> Result<(), Reason> {
        let words = command.argv().iter().map(ArgWord::as_str);
        let mut rest = vec!["exec", "-T", command.service().as_str()];
        rest.extend(words);
        self.compose(project, &rest).await
    }

    async fn stop(&self, project: &ProjectName) -> Result<(), Reason> {
        self.compose(project, &["stop"]).await
    }

    async fn start(&self, project: &ProjectName) -> Result<(), Reason> {
        self.compose(project, &["start"]).await
    }

    async fn archive(&self, job: &ArchiveJob) -> Result<(), Reason> {
        let image = self
            .image
            .as_deref()
            .ok_or_else(|| Reason::new(&"AEGIS_BACKUP_IMAGE is not set"))?;
        self.require(&volume_of(job)).await?;
        let request = copy_request(self.request(), job, image)?;
        self.run(&request, ARCHIVE_TIMEOUT).await
    }
}

/// The Docker name of the volume of a job: the compose project and the volume.
fn volume_of(job: &ArchiveJob) -> String {
    let source = job.source();
    format!("{}_{}", source.project(), source.volume())
}

/// `docker run` of the copy: the volume read-only, the folder of the file, and the keys as
/// arguments of `age`.
fn copy_request(
    request: ProcessRequest,
    job: &ArchiveJob,
    image: &str,
) -> Result<ProcessRequest, Reason> {
    let output = Path::new(job.output().as_str());
    let folder = output.parent().and_then(Path::to_str);
    let file = output.file_name().and_then(std::ffi::OsStr::to_str);
    let (Some(folder), Some(file)) = (folder, file) else {
        return Err(Reason::new(&"the archive has no folder or no file name"));
    };
    let mounts = [
        format!("{}:{DATA_MOUNT}:ro", volume_of(job)),
        format!("{folder}:{OUT_MOUNT}"),
    ];
    let request = request.arguments(["run", "--rm", "--network", "none", "--entrypoint", "sh"]);
    let request = request.arguments(["-v", &mounts[0], "-v", &mounts[1], image]);
    let request = request.arguments(["-c", SCRIPT, "sh", "-o", &format!("{OUT_MOUNT}/{file}")]);
    let keys = job.recipients().iter().flat_map(|key| ["-r", key.as_str()]);
    Ok(request.arguments(keys))
}
