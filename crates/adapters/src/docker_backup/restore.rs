//! The `docker` CLI side of a restore: look at a volume, keep its data in a safety volume, replace
//! it with a spooled archive, put the old data back and wait for a stack to be healthy.
//!
//! Like a backup, every step runs in a throw-away container with no network, and only the exit
//! status of a command is reported: its output can hold the data of the volume.

use std::path::Path;
use std::time::Duration;

use aegis_application::{Content, Execute, Patience, ProcessRequest, Reason, RestoreDocker};
use aegis_domain::{HostPath, ProjectName};

use super::{ARCHIVE_TIMEOUT, CONTROL_TIMEOUT, DockerBackup};
use crate::cli;

/// Where the volumes and the spool folder are mounted in the container.
const DATA: &str = "/aegis-data";
const SOURCE: &str = "/aegis-from";
const TARGET: &str = "/aegis-to";
const INPUT: &str = "/aegis-in";

/// How long to wait between two looks at the containers of a restored stack.
const POLL: Duration = Duration::from_secs(2);

const EMPTY: &str = "test -z \"$(ls -A /aegis-data)\"";
const VERIFY: &str = "set -eu; tar -tf \"/aegis-in/$1\" > /dev/null";
const COPY_ASIDE: &str = "set -eu; cp -a /aegis-from/. /aegis-to/";
const FILL: &str =
    "set -eu; find /aegis-data -mindepth 1 -delete; tar -C /aegis-data -xf \"/aegis-in/$1\"";
const PUT_BACK: &str =
    "set -eu; find /aegis-data -mindepth 1 -delete; cp -a /aegis-from/. /aegis-data/";

/// The Docker name of the volume of a source.
fn volume_name(source: &aegis_application::VolumeSource) -> String {
    format!("{}_{}", source.project(), source.volume())
}

/// The folder and the file name of a path.
fn split(path: &HostPath) -> Result<(String, String), Reason> {
    let path = Path::new(path.as_str());
    let folder = path.parent().and_then(Path::to_str);
    let file = path.file_name().and_then(std::ffi::OsStr::to_str);
    match (folder, file) {
        (Some(folder), Some(file)) => Ok((folder.to_owned(), file.to_owned())),
        _ => Err(Reason::new(&"the file has no folder or no name")),
    }
}

/// Where a spool file is: the folder to mount and the file in it.
struct Spooled {
    folder: String,
    file: String,
}

impl Spooled {
    fn of(path: &HostPath) -> Result<Self, Reason> {
        let (folder, file) = split(path)?;
        Ok(Self { folder, file })
    }
}

/// What a throw-away container does: the mounts it gets, the script it runs and the file name the
/// script is told about.
struct Chore<'chore> {
    mounts: Vec<String>,
    script: &'chore str,
    argument: Option<&'chore str>,
}

impl<'chore> Chore<'chore> {
    const fn running(script: &'chore str) -> Self {
        Self {
            mounts: Vec::new(),
            script,
            argument: None,
        }
    }

    fn mounting(self, mount: String) -> Self {
        let mut mounts = self.mounts;
        mounts.push(mount);
        Self { mounts, ..self }
    }

    fn told(self, argument: &'chore str) -> Self {
        Self {
            argument: Some(argument),
            ..self
        }
    }
}

/// What a look at the containers of a stack found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    Healthy,
    Waiting,
}

impl Standing {
    const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Healthy, Self::Healthy) => Self::Healthy,
            _ => Self::Waiting,
        }
    }
}

/// What one container says: its state, its exit code and its health, in that order.
fn judge(line: &str) -> Result<Standing, Reason> {
    let mut words = line.split_whitespace();
    let status = words.next();
    let code = words.next();
    let health = words.next();
    match (status, health) {
        (_, Some("unhealthy")) => Err(Reason::new(&"a container is unhealthy")),
        (Some("running"), None | Some("healthy")) => Ok(Standing::Healthy),
        (Some("exited"), _) if code == Some("0") => Ok(Standing::Healthy),
        (Some("exited" | "dead"), _) => Err(Reason::new(&"a container stopped")),
        _ => Ok(Standing::Waiting),
    }
}

/// The standing of the stack: healthy when every container is.
async fn worst_of<Run: Execute + Sync>(
    docker: &DockerBackup<Run>,
    containers: &[String],
) -> Result<Standing, Reason> {
    let mut standing = Standing::Healthy;
    for container in containers {
        standing = standing.and(docker.state_of(container).await?);
    }
    Ok(standing)
}

/// Look at the stack until it is healthy, which ends with an error when a container is not going to
/// be.
async fn settle<Run: Execute + Sync>(
    docker: &DockerBackup<Run>,
    project: &ProjectName,
) -> Result<(), Reason> {
    while docker.standing(project).await? == Standing::Waiting {
        tokio::time::sleep(POLL).await;
    }
    Ok(())
}

/// Delete the half-filled safety volume of a copy that failed, and give the copy's result back.
async fn clean_after<Run: Execute + Sync>(
    docker: &DockerBackup<Run>,
    safety: &str,
    copied: Result<(), Reason>,
) -> Result<(), Reason> {
    if copied.is_err() {
        docker.discard(safety).await.ok();
    }
    copied
}

fn expired() -> Reason {
    Reason::new(&"the stack was still not healthy when the wait ended")
}

impl<Run: Execute + Sync> DockerBackup<Run> {
    fn image_of(&self) -> Result<&str, Reason> {
        let named = self.image.as_deref();
        named.ok_or_else(|| Reason::new(&"AEGIS_BACKUP_IMAGE is not set"))
    }

    /// The `docker run` of a throw-away container that does `chore`.
    fn container(&self, chore: &Chore<'_>) -> Result<ProcessRequest, Reason> {
        let image = self.image_of()?;
        let request = self
            .request()
            .arguments(["run", "--rm", "--network", "none"]);
        let request = request.arguments(["--entrypoint", "sh"]);
        let request = chore
            .mounts
            .iter()
            .fold(request, |each, mount| each.arguments(["-v", mount]));
        let request = request.arguments([image, "-c", chore.script, "sh"]);
        Ok(request.arguments(chore.argument))
    }

    async fn exit_code_of(&self, request: &ProcessRequest, limit: Duration) -> Result<i32, Reason> {
        let output = self.runner.execute(request, limit).await?;
        let code = output.exit().exit_code();
        code.ok_or_else(|| Reason::new(&"docker was ended by a signal"))
    }

    async fn run_container(&self, chore: &Chore<'_>) -> Result<(), Reason> {
        let request = self.container(chore)?;
        self.run(&request, ARCHIVE_TIMEOUT).await
    }

    async fn find_content(
        &self,
        source: &aegis_application::VolumeSource,
    ) -> Result<Content, Reason> {
        let name = volume_name(source);
        self.require(&name).await?;
        let chore = Chore::running(EMPTY).mounting(format!("{name}:{DATA}:ro"));
        let request = self.container(&chore)?;
        match self.exit_code_of(&request, CONTROL_TIMEOUT).await? {
            0 => Ok(Content::Empty),
            1 => Ok(Content::Occupied),
            _ => Err(Reason::new(&"docker could not look into the volume")),
        }
    }

    async fn volume_exists(&self, name: &str) -> Result<bool, Reason> {
        let request = self.request().arguments(["volume", "inspect", name]);
        match self.exit_code_of(&request, CONTROL_TIMEOUT).await? {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(Reason::new(&"docker could not look for the volume")),
        }
    }

    async fn containers_of(&self, project: &ProjectName) -> Result<Vec<String>, Reason> {
        let request =
            self.request()
                .arguments(["compose", "-p", project.as_str(), "ps", "-a", "-q"]);
        let output = self.runner.execute(&request, CONTROL_TIMEOUT).await?;
        cli::succeeded(&output, "docker")?;
        let text = String::from_utf8_lossy(output.stdout()).into_owned();
        Ok(text.split_whitespace().map(str::to_owned).collect())
    }

    async fn state_of(&self, container: &str) -> Result<Standing, Reason> {
        let format = "{{.State.Status}} {{.State.ExitCode}} {{if .State.Health}}{{.State.Health.Status}}{{end}}";
        let request = self
            .request()
            .arguments(["inspect", "-f", format, container]);
        let output = self.runner.execute(&request, CONTROL_TIMEOUT).await?;
        cli::succeeded(&output, "docker")?;
        judge(&String::from_utf8_lossy(output.stdout()))
    }

    async fn standing(&self, project: &ProjectName) -> Result<Standing, Reason> {
        let containers = self.containers_of(project).await?;
        let present = (!containers.is_empty()).then_some(());
        present.ok_or_else(|| Reason::new(&"the stack has no containers"))?;
        worst_of(self, &containers).await
    }
}

impl<Run: Execute + Sync> RestoreDocker for DockerBackup<Run> {
    async fn content(&self, source: &aegis_application::VolumeSource) -> Result<Content, Reason> {
        self.find_content(source).await
    }

    async fn holds_safety_copy(
        &self,
        source: &aegis_application::VolumeSource,
    ) -> Result<bool, Reason> {
        self.volume_exists(&source.safety_name()).await
    }

    async fn verify(&self, spool: &HostPath) -> Result<(), Reason> {
        let spooled = Spooled::of(spool)?;
        let chore = Chore::running(VERIFY).mounting(format!("{}:{INPUT}:ro", spooled.folder));
        self.run_container(&chore.told(&spooled.file)).await
    }

    async fn keep_copy(&self, source: &aegis_application::VolumeSource) -> Result<(), Reason> {
        let safety = source.safety_name();
        let created = self.request().arguments(["volume", "create", &safety]);
        self.run(&created, CONTROL_TIMEOUT).await?;
        let chore = Chore::running(COPY_ASIDE)
            .mounting(format!("{}:{SOURCE}:ro", volume_name(source)))
            .mounting(format!("{safety}:{TARGET}"));
        let copied = self.run_container(&chore).await;
        clean_after(self, &safety, copied).await
    }

    async fn fill(
        &self,
        source: &aegis_application::VolumeSource,
        spool: &HostPath,
    ) -> Result<(), Reason> {
        let spooled = Spooled::of(spool)?;
        let chore = Chore::running(FILL)
            .mounting(format!("{}:{DATA}", volume_name(source)))
            .mounting(format!("{}:{INPUT}:ro", spooled.folder));
        self.run_container(&chore.told(&spooled.file)).await
    }

    async fn put_back(&self, source: &aegis_application::VolumeSource) -> Result<(), Reason> {
        let chore = Chore::running(PUT_BACK)
            .mounting(format!("{}:{DATA}", volume_name(source)))
            .mounting(format!("{}:{SOURCE}:ro", source.safety_name()));
        self.run_container(&chore).await
    }

    async fn drop_copy(&self, source: &aegis_application::VolumeSource) -> Result<(), Reason> {
        self.discard(&source.safety_name()).await
    }

    async fn wait_healthy(&self, project: &ProjectName, patience: Patience) -> Result<(), Reason> {
        let settled = tokio::time::timeout(patience.length(), settle(self, project)).await;
        settled.unwrap_or_else(|_| Err(expired()))
    }
}

impl<Run: Execute + Sync> DockerBackup<Run> {
    async fn discard(&self, volume: &str) -> Result<(), Reason> {
        let request = self.request().arguments(["volume", "rm", volume]);
        self.run(&request, CONTROL_TIMEOUT).await
    }
}
