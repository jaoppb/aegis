//! The Docker adapters of removal: finds the compose projects Aegis left behind, and deletes the
//! data of a purged one.
//!
//! Both read the labels Compose puts on the containers and volumes it creates, so nothing about
//! what ran has to be stored: the host stays disposable.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_application::{
    Execute, ProcessOutput, ProcessRequest, Program, Projects, Purger, Reason, SafePath,
    SidecarImages, Surroundings,
};
use aegis_domain::{Detail, Leftover, Leftovers, ProjectName, Remains, Tombstone};

use crate::cli;
use crate::tokio_runtime::TokioRunner;

/// How long one Docker query or delete may take.
const DOCKER_TIMEOUT: Duration = Duration::from_mins(5);

/// The label Compose puts on everything a project creates.
const PROJECT_LABEL: &str = "com.docker.compose.project";

/// The label of the directory Compose was run from.
const DIRECTORY_LABEL: &str = "com.docker.compose.project.working_dir";

/// The `docker` executable and the runner that starts it in the sandbox the adapters share.
#[derive(Debug, Clone)]
struct Docker<Run> {
    program: String,
    runner: Run,
}

fn failure(output: &ProcessOutput) -> Reason {
    let stderr = String::from_utf8_lossy(output.stderr());
    Reason::new(&format!(
        "docker exited with {}: {}",
        output.exit(),
        stderr.trim()
    ))
}

impl<Run: Execute> Docker<Run> {
    /// A run of `docker` with `arguments`.
    fn request<Texts>(&self, arguments: Texts) -> ProcessRequest
    where
        Texts: IntoIterator,
        Texts::Item: Into<String>,
    {
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        ProcessRequest::new(Program::new(&self.program), surroundings).arguments(arguments)
    }

    async fn succeed(&self, request: ProcessRequest) -> Result<ProcessOutput, Reason> {
        let output = self.runner.execute(&request, DOCKER_TIMEOUT).await?;
        output
            .exit()
            .succeeded()
            .then_some(output.clone())
            .ok_or_else(|| failure(&output))
    }
}

/// One container of a compose project.
struct Container {
    identifier: String,
    project: String,
    directory: String,
}

fn parse_containers(text: &str) -> Vec<Container> {
    let rows = text.lines().map(|line| line.splitn(3, '\t'));
    let fields = rows.map(|mut parts| (parts.next(), parts.next(), parts.next()));
    fields
        .filter_map(|(identifier, project, directory)| {
            Some(Container {
                identifier: identifier?.to_owned(),
                project: project?.to_owned(),
                directory: directory?.to_owned(),
            })
        })
        .collect()
}

/// A volume and the project it belongs to.
struct Labelled {
    volume: String,
    project: String,
}

fn parse_volumes(text: &str) -> Vec<Labelled> {
    let rows = text.lines().filter_map(|line| line.split_once('\t'));
    rows.map(|(volume, project)| Labelled {
        volume: volume.to_owned(),
        project: project.to_owned(),
    })
    .collect()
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
pub struct DockerProjects<Run = TokioRunner> {
    docker: Docker<Run>,
    scope: Scope,
}

impl DockerProjects {
    /// Projects started from under `directory`, the host's directory in the checkout, with the
    /// `docker` from the `PATH`.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(directory: Directory) -> Self {
        Self::with_program("docker", directory)
    }

    /// The same with the `program` executable.
    #[must_use]
    pub fn with_program<Name: Into<String>, Directory: Into<PathBuf>>(
        program: Name,
        directory: Directory,
    ) -> Self {
        Self::with_runner(program, directory, TokioRunner::default())
    }
}

impl<Run> DockerProjects<Run> {
    /// The same with the `program` executable, run by `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>, Directory: Into<PathBuf>>(
        program: Name,
        directory: Directory,
        runner: Run,
    ) -> Self {
        Self {
            docker: Docker {
                program: program.into(),
                runner,
            },
            scope: Scope {
                directory: directory.into(),
                own_container: None,
            },
        }
    }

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

impl<Run: Execute> DockerProjects<Run> {
    async fn containers(&self) -> Result<Vec<Container>, Reason> {
        let format = format!(
            "{{{{.ID}}}}\t{{{{.Label \"{PROJECT_LABEL}\"}}}}\t{{{{.Label \"{DIRECTORY_LABEL}\"}}}}"
        );
        let label = format!("label={PROJECT_LABEL}");
        let arguments = ["ps", "-a", "--no-trunc", "--filter", &label];
        let request = self
            .docker
            .request(arguments)
            .arguments(["--format", &format]);
        let output = self.docker.succeed(request).await?;
        Ok(parse_containers(&String::from_utf8_lossy(output.stdout())))
    }

    async fn volumes(&self) -> Result<Vec<Labelled>, Reason> {
        let format = format!("{{{{.Name}}}}\t{{{{.Label \"{PROJECT_LABEL}\"}}}}");
        let label = format!("label={PROJECT_LABEL}");
        let arguments = ["volume", "ls", "--filter", &label];
        let request = self
            .docker
            .request(arguments)
            .arguments(["--format", &format]);
        let output = self.docker.succeed(request).await?;
        Ok(parse_volumes(&String::from_utf8_lossy(output.stdout())))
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

impl<Run: Execute> Projects for DockerProjects<Run> {
    async fn leftovers(&self) -> Result<Leftovers, Reason> {
        let containers = self.containers().await?;
        let volumes = self.volumes().await?;
        Ok(leftovers_of(&containers, &volumes, &self.scope))
    }
}

/// Deletes the data of a purged stack with the `docker` CLI: its labelled volumes, and its host
/// paths through a throw-away container, which also reaches files a rootless daemon owns.
#[derive(Debug, Clone)]
pub struct DockerPurger<Run = TokioRunner> {
    docker: Docker<Run>,
}

impl Default for DockerPurger {
    fn default() -> Self {
        Self::with_program("docker")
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
    /// A purger that runs the `program` executable.
    #[must_use]
    pub fn with_program<Name: Into<String>>(program: Name) -> Self {
        Self::with_runner(program, TokioRunner::default())
    }
}

impl<Run> DockerPurger<Run> {
    /// A purger that runs the `program` executable with `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>>(program: Name, runner: Run) -> Self {
        Self {
            docker: Docker {
                program: program.into(),
                runner,
            },
        }
    }
}

impl<Run: Execute> DockerPurger<Run> {
    async fn labelled_volumes(&self, project: &ProjectName) -> Result<Vec<String>, Reason> {
        let label = format!("label={PROJECT_LABEL}={project}");
        let request = self
            .docker
            .request(["volume", "ls", "--quiet", "--filter"])
            .argument(label);
        let output = self.docker.succeed(request).await?;
        let text = String::from_utf8_lossy(output.stdout());
        Ok(text.lines().map(str::to_owned).collect())
    }

    async fn remove_named(&self, names: &[String]) -> Result<(), Reason> {
        let request =
            (!names.is_empty()).then(|| self.docker.request(["volume", "rm"]).arguments(names));
        match request {
            Some(request) => self.docker.succeed(request).await.map(drop),
            None => Ok(()),
        }
    }
}

fn plain_volume(name: &str) -> Result<(), Reason> {
    let bad = name.is_empty() || name.starts_with('-');
    (!bad)
        .then_some(())
        .ok_or_else(|| Reason::new(&"a volume has an unusable name"))
}

impl<Run: Execute> Purger for DockerPurger<Run> {
    async fn remove_volumes(&self, tombstone: &Tombstone) -> Result<(), Reason> {
        let names = self.labelled_volumes(tombstone.project()).await?;
        names.iter().try_for_each(|name| plain_volume(name))?;
        self.remove_named(&names).await
    }

    async fn remove_path(&self, tombstone: &Tombstone, path: &SafePath) -> Result<(), Reason> {
        let host = format!("/:{HOST_ROOT}");
        let sandbox = ["run", "--rm", "--network", "none", "--entrypoint", "sh"];
        let request = self.docker.request(sandbox).arguments(["-v", &host]);
        let images = SidecarImages::from_pins(tombstone.images().clone());
        let request = request
            .argument(images.tailscale())
            .arguments(["-c", REMOVE_SCRIPT]);
        let request = request.arguments(["sh", path.path().as_str(), HOST_ROOT]);
        self.docker.succeed(request).await.map(drop)
    }
}

#[cfg(test)]
mod tests;
