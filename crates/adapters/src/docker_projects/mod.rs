//! The Docker adapters of removal: finds the compose projects Aegis left behind, and deletes the
//! data of a purged one.
//!
//! Both read the labels Compose puts on the containers and volumes it creates, so nothing about
//! what ran has to be stored: the host stays disposable.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_application::{Clock, Projects, Purger, Reason, SafePath, SidecarImages};
use aegis_domain::{Detail, Leftover, Leftovers, ProjectName, Remains, Tombstone};
use bollard::models::{ContainerSummary, Volume};

use crate::engine::{Engine, Fault, Filter, Finished, PROJECT_LABEL, Throwaway};
use crate::tokio_runtime::TokioClock;

/// How long one Docker query or delete may take.
const DOCKER_TIMEOUT: Duration = Duration::from_mins(5);

/// The label of the directory Compose was run from.
const DIRECTORY_LABEL: &str = "com.docker.compose.project.working_dir";

/// One container of a compose project.
struct Container {
    identifier: String,
    project: String,
    directory: String,
}

impl Container {
    fn listed(summary: ContainerSummary) -> Self {
        let mut labels = summary.labels.unwrap_or_default();
        Self {
            identifier: summary.id.unwrap_or_default(),
            project: labels.remove(PROJECT_LABEL).unwrap_or_default(),
            directory: labels.remove(DIRECTORY_LABEL).unwrap_or_default(),
        }
    }
}

/// A volume and the project it belongs to.
struct Labelled {
    volume: String,
    project: String,
}

impl Labelled {
    fn listed(volume: Volume) -> Self {
        let mut labels = volume.labels;
        Self {
            volume: volume.name,
            project: labels.remove(PROJECT_LABEL).unwrap_or_default(),
        }
    }
}

/// What counts as this host's: containers started from under `scope`, and not the agent's own.
#[derive(Debug, Clone)]
struct Scope {
    directory: PathBuf,
    own_container: Option<String>,
}

impl Scope {
    fn holds(&self, container: &Container) -> bool {
        let inside = Path::new(&container.directory).starts_with(&self.directory);
        inside && !self.is_own(&container.identifier)
    }

    fn is_own(&self, identifier: &str) -> bool {
        let same = |own: &String| own.starts_with(identifier) || identifier.starts_with(own);
        !identifier.is_empty() && self.own_container.as_ref().is_some_and(same)
    }
}

/// Reads the projects of the host from the labels on its containers and volumes.
#[derive(Debug, Clone)]
pub struct DockerProjects<Time = TokioClock> {
    engine: Engine<Time>,
    scope: Scope,
}

impl DockerProjects {
    /// Projects started from under `directory`, the host's directory in the checkout, on the
    /// daemon `DOCKER_HOST` names.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(directory: Directory) -> Self {
        Self {
            engine: Engine::from_environment(),
            scope: Scope {
                directory: directory.into(),
                own_container: None,
            },
        }
    }

    /// The same projects, read from the daemon listening on the unix socket at `socket`.
    #[must_use]
    pub fn on_socket<Socket: Into<PathBuf>>(self, socket: Socket) -> Self {
        Self {
            engine: Engine::listening_on(socket),
            ..self
        }
    }
}

impl<Time> DockerProjects<Time> {
    /// The same projects, never counting the container `identifier` or its project: it is the
    /// agent itself. An empty `identifier` excludes nothing.
    #[must_use]
    pub fn excluding(self, identifier: &str) -> Self {
        let own = (!identifier.is_empty()).then(|| identifier.to_owned());
        let scope = Scope {
            own_container: own,
            ..self.scope
        };
        Self { scope, ..self }
    }
}

impl<Time: Clock + Sync> DockerProjects<Time> {
    async fn containers(&self) -> Result<Vec<Container>, Reason> {
        let filter = Filter::default()
            .matching("label", PROJECT_LABEL)
            .including_stopped();
        let listed = self.engine.list(&filter, DOCKER_TIMEOUT).await;
        let listed = listed.map_err(|fault| fault.quoted())?;
        Ok(listed.into_iter().map(Container::listed).collect())
    }

    async fn volumes(&self) -> Result<Vec<Labelled>, Reason> {
        let listed = self.engine.volumes(PROJECT_LABEL, DOCKER_TIMEOUT).await;
        let listed = listed.map_err(|fault| fault.quoted())?;
        Ok(listed.into_iter().map(Labelled::listed).collect())
    }
}

/// The projects with a container this host does not own, so they are not its to take down.
fn foreign(containers: &[Container], scope: &Scope) -> BTreeSet<String> {
    let outside = containers
        .iter()
        .filter(|container| !scope.holds(container));
    outside.map(|container| container.project.clone()).collect()
}

fn leftovers_of(containers: &[Container], volumes: &[Labelled], scope: &Scope) -> Leftovers {
    let foreign = foreign(containers, scope);
    let mut found: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for container in containers {
        found.entry(container.project.as_str()).or_default();
    }
    for labelled in volumes {
        let kept = found.entry(labelled.project.as_str()).or_default();
        kept.push(labelled.volume.as_str());
    }
    let owned = found
        .into_iter()
        .filter(|(project, _)| !foreign.contains(*project));
    Leftovers::new(
        owned
            .filter_map(|(project, kept)| leftover(project, &kept))
            .collect(),
    )
}

fn leftover(project: &str, volumes: &[&str]) -> Option<Leftover> {
    let name = ProjectName::parse(project)?;
    let lines = volumes
        .iter()
        .map(|volume| Detail::new(&format!("volume {volume}")));
    Some(Leftover::new(name, Remains::new(lines.collect())))
}

impl<Time: Clock + Sync> Projects for DockerProjects<Time> {
    async fn leftovers(&self) -> Result<Leftovers, Reason> {
        let containers = self.containers().await?;
        let volumes = self.volumes().await?;
        Ok(leftovers_of(&containers, &volumes, &self.scope))
    }
}

/// Deletes the data of a purged stack with the Engine API: its labelled volumes, and its host
/// paths through a throw-away container, which also reaches files a rootless daemon owns.
#[derive(Debug, Clone)]
pub struct DockerPurger<Time = TokioClock> {
    engine: Engine<Time>,
}

impl Default for DockerPurger {
    fn default() -> Self {
        Self {
            engine: Engine::from_environment(),
        }
    }
}

/// The shell that deletes a directory of the host.
///
/// The directory is `$1`, and the host's root is mounted at `$2`. It walks the
/// path one segment at a time and refuses a symlink in any of them, so the delete can never
/// follow a link out of the path that was checked. A path that is already gone is a success, and
/// anything that is not a directory (a socket, a device, a file) is refused.
const REMOVE_SCRIPT: &str = "set -f; IFS=/; p=\"$2\"; for s in $1; do [ -z \"$s\" ] && continue; p=\"$p/$s\"; [ -L \"$p\" ] && exit 2; done; [ -e \"$p\" ] || exit 0; [ -d \"$p\" ] || exit 3; rm -rf -- \"$p\"";

/// Where the host's root is mounted in the throw-away container.
const HOST_ROOT: &str = "/host";

impl DockerPurger {
    /// A purger on the daemon listening on the unix socket at `socket`.
    #[must_use]
    pub fn with_socket<Socket: Into<PathBuf>>(socket: Socket) -> Self {
        Self {
            engine: Engine::listening_on(socket),
        }
    }
}

impl<Time: Clock + Sync> DockerPurger<Time> {
    async fn labelled_volumes(&self, project: &ProjectName) -> Result<Vec<String>, Reason> {
        let label = format!("{PROJECT_LABEL}={project}");
        let listed = self.engine.volumes(&label, DOCKER_TIMEOUT).await;
        let listed = listed.map_err(|fault| fault.quoted())?;
        Ok(listed.into_iter().map(|volume| volume.name).collect())
    }
}

/// Remove every one of `names`, then report the first that could not be.
async fn remove_named<Time: Clock + Sync>(
    engine: &Engine<Time>,
    names: &[String],
) -> Result<(), Reason> {
    let mut outcome = Ok(());
    for name in names {
        outcome = outcome.and(engine.remove_volume(name, DOCKER_TIMEOUT).await);
    }
    outcome.map_err(|fault: Fault| fault.quoted())
}

fn plain_volume(name: &str) -> Result<(), Reason> {
    let bad = name.is_empty() || name.starts_with('-');
    (!bad)
        .then_some(())
        .ok_or_else(|| Reason::new(&"a volume has an unusable name"))
}

impl<Time: Clock + Sync> Purger for DockerPurger<Time> {
    async fn remove_volumes(&self, tombstone: &Tombstone) -> Result<(), Reason> {
        let names = self.labelled_volumes(tombstone.project()).await?;
        names.iter().try_for_each(|name| plain_volume(name))?;
        remove_named(&self.engine, &names).await
    }

    async fn remove_path(&self, tombstone: &Tombstone, path: &SafePath) -> Result<(), Reason> {
        let images = SidecarImages::from_pins(tombstone.images().clone());
        let job = Throwaway::new(images.tailscale(), "sh")
            .binding(format!("/:{HOST_ROOT}"))
            .arguments(["-c", REMOVE_SCRIPT])
            .arguments(["sh", path.path().as_str(), HOST_ROOT])
            .reading_stderr();
        let finished = self.engine.run(&job, DOCKER_TIMEOUT).await;
        let finished = finished.map_err(|fault| fault.quoted())?;
        exited_zero(&finished)
    }
}

/// A [`Reason`] with the exit code and what the command wrote, unless it exited with zero.
fn exited_zero(finished: &Finished) -> Result<(), Reason> {
    let failed = || {
        Reason::new(&format!(
            "the container exited with {}: {}",
            finished.code(),
            finished.stderr().trim()
        ))
    };
    (finished.code() == 0).then_some(()).ok_or_else(failed)
}

#[cfg(test)]
mod tests;
