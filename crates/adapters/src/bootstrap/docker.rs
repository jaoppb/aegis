//! The compose runner of bootstrap for the stacks rendered below the bootstrap directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_application::{
    AuthKey, BootstrapError, BuiltServices, ComposeRunner, DeployRequest, Environment, Execute,
    ExtraFiles, Extras, KEY_VARIABLE, ProcessRequest, Program, Reason, StackParser, StackRunner,
    Surroundings, Target,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, StackName};

use crate::cli;
use crate::tokio_runtime::TokioRunner;
use crate::{
    DecryptingCompose, DockerCompose, HostValues, SecretPorts, SerdeStackParser, SopsDecrypt,
    TmpfsStore,
};

/// The commit a bootstrap deploy names. No service is built, so no image is tagged with it.
const NO_BUILD_COMMIT: &str = "0000000";

/// How long listing the services or the containers of a stack may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(30);

/// Brings the stacks below `directory` up with `docker compose`, decrypting their secrets with
/// the host's own age key exactly as the agent will.
#[derive(Debug, Clone)]
pub struct ComposeStacks {
    directory: PathBuf,
    program: String,
}

impl ComposeStacks {
    /// The stacks rendered below `directory`, run with `docker` from the `PATH`.
    #[must_use]
    pub fn new(directory: PathBuf) -> Self {
        Self::with_program("docker", directory)
    }

    /// The stacks rendered below `directory`, run with the `program` executable.
    #[must_use]
    pub fn with_program(program: impl Into<String>, directory: PathBuf) -> Self {
        Self {
            directory,
            program: program.into(),
        }
    }
}

fn environment_of(key: Option<&AuthKey>) -> Environment {
    let mut variables = BTreeMap::new();
    if let Some(key) = key {
        variables.insert(KEY_VARIABLE.to_owned(), key.expose().to_owned());
    }
    Environment::new(variables)
}

async fn request(
    directory: &Path,
    stack: &StackName,
    key: Option<&AuthKey>,
) -> Result<DeployRequest, Reason> {
    let relative =
        RepoPath::new(format!("aegis/{stack}")).map_err(|failure| Reason::new(&failure))?;
    let file = directory.join(relative.as_str()).join("compose.yaml");
    let text = tokio::fs::read_to_string(&file)
        .await
        .map_err(|failure| Reason::new(&failure.kind()))?;
    let summary = SerdeStackParser::offline()
        .parse_compose(&text)
        .map_err(|failure| Reason::new(&failure))?;
    let project = ProjectName::for_stack(stack).map_err(|failure| Reason::new(&failure))?;
    let commit = CommitSha::new(NO_BUILD_COMMIT).map_err(|failure| Reason::new(&failure))?;
    let target = Target::new(project, relative);
    let extras = Extras::new(ExtraFiles::default(), environment_of(key)).with_sources(summary);
    Ok(DeployRequest::new(target, commit, BuiltServices::default()).with_extras(extras))
}

impl ComposeStacks {
    /// Run `docker compose` for `stack` with `arguments` after `-p <project> -f compose.yaml`, and
    /// return its output, or `None` when it does not succeed.
    async fn listed(&self, stack: &StackName, arguments: &[&str]) -> Option<String> {
        let project = format!("aegis-{stack}");
        let directory = self.directory.join("aegis").join(stack.as_str());
        let request = self
            .docker()
            .in_directory(directory)
            .arguments(["compose", "-p", &project, "-f", "compose.yaml"])
            .arguments(arguments.iter().copied());
        Self::output_of(request).await
    }

    fn docker(&self) -> ProcessRequest {
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        ProcessRequest::new(Program::new(&self.program), surroundings)
    }

    async fn output_of(request: ProcessRequest) -> Option<String> {
        let output = TokioRunner::default()
            .execute(&request, LIST_TIMEOUT)
            .await
            .ok()?;
        output
            .exit()
            .succeeded()
            .then(|| String::from_utf8_lossy(output.stdout()).into_owned())
    }
}

/// Whether `line` (`service|state|health`) says `service` runs, healthy where it has a check.
fn row_runs(line: &str, service: &str) -> bool {
    match line.split('|').collect::<Vec<_>>().as_slice() {
        [name, "running", health] => *name == service && matches!(*health, "" | "healthy"),
        _ => false,
    }
}

/// The services of a stack, one name per line, and its containers, one `service|state|health`
/// per line.
struct Snapshot {
    services: String,
    containers: String,
}

impl Snapshot {
    /// Whether every service has a running (and, with a health check, healthy) container.
    fn all_running(&self) -> bool {
        let wanted: Vec<&str> = self
            .services
            .lines()
            .filter(|name| !name.is_empty())
            .collect();
        let runs = |name: &&str| self.containers.lines().any(|line| row_runs(line, name));
        !wanted.is_empty() && wanted.iter().all(runs)
    }
}

impl ComposeStacks {
    async fn snapshot(&self, stack: &StackName) -> Option<Snapshot> {
        let services = self.listed(stack, &["config", "--services"]).await?;
        let format = "{{.Service}}|{{.State}}|{{.Health}}";
        let containers = self.listed(stack, &["ps", "--format", format]).await?;
        Some(Snapshot {
            services,
            containers,
        })
    }
}

/// The container ids of `listing`, one per line.
fn ids_of(listing: &str) -> Vec<&str> {
    listing
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

/// The command that removes by hand what [`ComposeStacks::clear_stale`] could not.
fn fix_command(project: &str) -> String {
    format!(
        "docker ps -a --filter label=com.docker.compose.project={project} --filter status=created -q | xargs -r docker rm"
    )
}

fn unremoved(project: &str) -> String {
    let fix = fix_command(project);
    format!("could not remove the stale containers of {project}; run `{fix}` and rerun bootstrap")
}

impl ComposeStacks {
    async fn remove(&self, project: &str) -> Option<()> {
        let label = format!("label=com.docker.compose.project={project}");
        let listing = self
            .docker()
            .arguments(["ps", "-a", "--filter", &label, "--filter", "status=created"])
            .arguments(["--format", "{{.ID}}"]);
        let listing = Self::output_of(listing).await?;
        self.delete(ids_of(&listing)).await
    }

    async fn delete(&self, ids: Vec<&str>) -> Option<()> {
        let removal = self
            .docker()
            .arguments(["rm"])
            .arguments(ids.iter().copied());
        match ids.as_slice() {
            [] => Some(()),
            _ => Self::output_of(removal).await.map(drop),
        }
    }
}

impl StackRunner for ComposeStacks {
    async fn clear_stale(&self, stack: &StackName) -> Result<(), BootstrapError> {
        let project = format!("aegis-{stack}");
        let removed = self.remove(&project).await;
        removed.ok_or_else(|| BootstrapError::Run(Reason::new(&unremoved(&project))))
    }

    async fn is_running(&self, stack: &StackName) -> Result<bool, BootstrapError> {
        let snapshot = self.snapshot(stack).await;
        Ok(snapshot.is_some_and(|found| found.all_running()))
    }

    async fn start(&self, stack: &StackName, key: Option<&AuthKey>) -> Result<(), BootstrapError> {
        let deploy = request(&self.directory, stack, key).await;
        let deploy = deploy.map_err(BootstrapError::Run)?;
        let secrets = SecretPorts::new(SopsDecrypt::default(), TmpfsStore::from_environment());
        let values = HostValues::of_this_user().await;
        let values = values.map_err(|failure| BootstrapError::Run(Reason::new(&failure)))?;
        let docker =
            DockerCompose::with_program(&self.program, &self.directory).with_host_values(values);
        let compose = DecryptingCompose::new(docker, secrets, &self.directory);
        let done = compose.converge(&deploy).await;
        done.map_err(|failure| BootstrapError::Run(failure.reason().clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::ids_of;

    #[test]
    fn blank_lines_and_padding_are_not_container_ids() {
        assert_eq!(ids_of("3f2a9c\n\n  b71d04 \n"), ["3f2a9c", "b71d04"]);
        assert_eq!(ids_of(""), Vec::<&str>::new());
    }
}
