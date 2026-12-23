//! The Docker side of a restore: look at a volume, keep its data in a safety volume, replace
//! it with a spooled archive, put the old data back and wait for a stack to be healthy.
//!
//! Like a backup, every step runs in a throw-away container with no network, and only the exit
//! status of a command is reported: its output can hold the data of the volume.

use std::path::Path;
use std::time::Duration;

use aegis_application::{Clock, Content, Execute, Patience, Reason, RestoreDocker};
use aegis_domain::{HostPath, ProjectName};
use bollard::models::ContainerInspectResponse;

use super::{CONTROL_TIMEOUT, DockerBackup};
use crate::engine::{Filter, Inspected, Throwaway};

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

/// Where a spool file is: the folder to mount and the file in it.
struct Spooled {
    folder: String,
    file: String,
}

impl Spooled {
    fn from_spool(path: &HostPath) -> Result<Self, Reason> {
        let path = Path::new(path.as_str());
        let folder = path.parent().and_then(Path::to_str);
        let file = path.file_name().and_then(std::ffi::OsStr::to_str);
        match (folder, file) {
            (Some(folder), Some(file)) => Ok(Self {
                folder: folder.to_owned(),
                file: file.to_owned(),
            }),
            _ => Err(Reason::new(&"the file has no folder or no name")),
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

/// What one container says about its stack.
fn judge(described: &ContainerInspectResponse) -> Result<Standing, Reason> {
    let status = Inspected::status(described);
    let health = Inspected::health(described);
    match (status.as_str(), health.as_str()) {
        (_, "unhealthy") => Err(Reason::new(&"a container is unhealthy")),
        ("running", "none" | "healthy") => Ok(Standing::Healthy),
        ("exited", _) if Inspected::exit_code(described) == 0 => Ok(Standing::Healthy),
        ("exited" | "dead", _) => Err(Reason::new(&"a container stopped")),
        _ => Ok(Standing::Waiting),
    }
}

/// The standing of the stack: healthy when every container is.
async fn worst_of<Run: Execute + Sync, Time: Clock + Sync>(
    docker: &DockerBackup<Run, Time>,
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
async fn settle<Run: Execute + Sync, Time: Clock + Sync>(
    docker: &DockerBackup<Run, Time>,
    project: &ProjectName,
) -> Result<(), Reason> {
    while docker.standing(project).await? == Standing::Waiting {
        tokio::time::sleep(POLL).await;
    }
    Ok(())
}

/// Delete the half-filled safety volume of a copy that failed, and give the copy's result back.
async fn clean_after<Run: Execute + Sync, Time: Clock + Sync>(
    docker: &DockerBackup<Run, Time>,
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

impl<Run: Execute + Sync, Time: Clock + Sync> DockerBackup<Run, Time> {
    fn image_of(&self) -> Result<&str, Reason> {
        let named = self.image.as_deref();
        named.ok_or_else(|| Reason::new(&"AEGIS_BACKUP_IMAGE is not set"))
    }

    /// A throw-away container that runs `script`.
    fn chore(&self, script: &str) -> Result<Throwaway, Reason> {
        Ok(Throwaway::new(self.image_of()?, "sh").arguments(["-c", script, "sh"]))
    }

    async fn find_content(
        &self,
        source: &aegis_application::VolumeSource,
    ) -> Result<Content, Reason> {
        let name = volume_name(source);
        self.require(&name).await?;
        let job = self.chore(EMPTY)?.binding(format!("{name}:{DATA}:ro"));
        let finished = self.engine.run(&job, CONTROL_TIMEOUT).await?;
        match finished.code() {
            0 => Ok(Content::Empty),
            1 => Ok(Content::Occupied),
            _ => Err(Reason::new(&"docker could not look into the volume")),
        }
    }

    async fn containers_of(&self, project: &ProjectName) -> Result<Vec<String>, Reason> {
        let filter = Filter::project(project).including_stopped();
        let listed = self.engine.list(&filter, CONTROL_TIMEOUT).await?;
        Ok(listed
            .into_iter()
            .filter_map(|summary| summary.id)
            .collect())
    }

    async fn state_of(&self, container: &str) -> Result<Standing, Reason> {
        judge(&self.engine.inspect(container, CONTROL_TIMEOUT).await?)
    }

    async fn standing(&self, project: &ProjectName) -> Result<Standing, Reason> {
        let containers = self.containers_of(project).await?;
        let present = (!containers.is_empty()).then_some(());
        present.ok_or_else(|| Reason::new(&"the stack has no containers"))?;
        worst_of(self, &containers).await
    }
}

impl<Run: Execute + Sync, Time: Clock + Sync> RestoreDocker for DockerBackup<Run, Time> {
    async fn content(&self, source: &aegis_application::VolumeSource) -> Result<Content, Reason> {
        self.find_content(source).await
    }

    async fn holds_safety_copy(
        &self,
        source: &aegis_application::VolumeSource,
    ) -> Result<bool, Reason> {
        let name = source.safety_name();
        Ok(self.engine.has_volume(&name, CONTROL_TIMEOUT).await?)
    }

    async fn verify(&self, spool: &HostPath) -> Result<(), Reason> {
        let spooled = Spooled::from_spool(spool)?;
        let job = self
            .chore(VERIFY)?
            .arguments([spooled.file.as_str()])
            .binding(format!("{}:{INPUT}:ro", spooled.folder));
        self.succeed(&job).await
    }

    async fn keep_copy(&self, source: &aegis_application::VolumeSource) -> Result<(), Reason> {
        let safety = source.safety_name();
        self.engine.create_volume(&safety, CONTROL_TIMEOUT).await?;
        let job = self
            .chore(COPY_ASIDE)?
            .binding(format!("{}:{SOURCE}:ro", volume_name(source)))
            .binding(format!("{safety}:{TARGET}"));
        let copied = self.succeed(&job).await;
        clean_after(self, &safety, copied).await
    }

    async fn fill(
        &self,
        source: &aegis_application::VolumeSource,
        spool: &HostPath,
    ) -> Result<(), Reason> {
        let spooled = Spooled::from_spool(spool)?;
        let job = self
            .chore(FILL)?
            .arguments([spooled.file.as_str()])
            .binding(format!("{}:{DATA}", volume_name(source)))
            .binding(format!("{}:{INPUT}:ro", spooled.folder));
        self.succeed(&job).await
    }

    async fn put_back(&self, source: &aegis_application::VolumeSource) -> Result<(), Reason> {
        let job = self
            .chore(PUT_BACK)?
            .binding(format!("{}:{DATA}", volume_name(source)))
            .binding(format!("{}:{SOURCE}:ro", source.safety_name()));
        self.succeed(&job).await
    }

    async fn drop_copy(&self, source: &aegis_application::VolumeSource) -> Result<(), Reason> {
        self.discard(&source.safety_name()).await
    }

    async fn wait_healthy(&self, project: &ProjectName, patience: Patience) -> Result<(), Reason> {
        let settled = tokio::time::timeout(patience.length(), settle(self, project)).await;
        settled.unwrap_or_else(|_| Err(expired()))
    }
}

impl<Run: Execute + Sync, Time: Clock + Sync> DockerBackup<Run, Time> {
    async fn discard(&self, volume: &str) -> Result<(), Reason> {
        Ok(self.engine.remove_volume(volume, CONTROL_TIMEOUT).await?)
    }
}
