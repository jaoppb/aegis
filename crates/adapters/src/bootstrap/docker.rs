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
    let project = ProjectName::of(stack).map_err(|failure| Reason::new(&failure))?;
    let commit = CommitSha::new(NO_BUILD_COMMIT).map_err(|failure| Reason::new(&failure))?;
    let target = Target::new(project, relative);
    let extras = Extras::new(ExtraFiles::default(), environment_of(key)).with_sources(summary);
    Ok(DeployRequest::new(target, commit, BuiltServices::default()).with_extras(extras))
}

impl ComposeStacks {
    /// Run `docker compose` for `stack` with `arguments` after `-p <project> -f compose.yaml`, and
    /// return its output, or `None` when it does not succeed.
    async fn listed(&self, stack: &StackName, arguments: &[&str]) -> Option<String> {
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        let request = ProcessRequest::new(Program::new(&self.program), surroundings);
        let project = format!("aegis-{stack}");
        let directory = self.directory.join("aegis").join(stack.as_str());
        let request = request
            .in_directory(directory)
            .arguments(["compose", "-p", &project, "-f", "compose.yaml"])
            .arguments(arguments.iter().copied());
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

impl StackRunner for ComposeStacks {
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
