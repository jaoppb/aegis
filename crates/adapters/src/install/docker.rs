//! The compose runner of install for the stacks rendered below the install directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_application::{
    AuthKey, BuiltServices, ComposeRunner, DeployRequest, Environment, Execute, ExtraFiles, Extras,
    InstallError, KEY_VARIABLE, ProcessRequest, Program, Reason, SecretStore, StackParser,
    StackRunner, Surroundings, Target,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, StackName};
use bollard::models::ContainerInspectResponse;

use crate::cli;
use crate::compose_program::{ComposeMissing, find_compose_program};
use crate::engine::{self, Engine, Filter, Inspected};
use crate::tokio_runtime::TokioRunner;
use crate::{
    DecryptingCompose, DockerCompose, HostValues, SecretPorts, SerdeStackParser, SopsDecrypt,
    TmpfsStore,
};

/// The commit an install deploy names. No service is built, so no image is tagged with it.
const NO_BUILD_COMMIT: &str = "0000000";

/// The label of a container started by `compose run`, which is not a service's own.
const ONE_OFF_LABEL: &str = "com.docker.compose.oneoff";

/// How long listing the services or the containers of a stack may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(30);

/// Brings the stacks below `directory` up with Compose and looks at their containers through the
/// Engine API.
///
/// Their secrets are decrypted with the age key file install generated or found, never the one the
/// invoking user's environment points at.
#[derive(Debug, Clone)]
pub struct ComposeStacks {
    directory: PathBuf,
    program: Result<String, ComposeMissing>,
    engine: Engine,
    key: PathBuf,
}

impl ComposeStacks {
    /// The stacks rendered below `directory`, run with the `docker-compose` of this host and
    /// decrypted with the age key file at `key`.
    #[must_use]
    pub fn new(directory: PathBuf, key: PathBuf) -> Self {
        Self {
            directory,
            program: find_compose_program(),
            engine: Engine::from_environment(),
            key,
        }
    }

    /// The stacks rendered below `directory`, run with the `program` executable and decrypted with
    /// the age key file at `key`.
    #[must_use]
    pub fn with_program(program: impl Into<String>, directory: PathBuf, key: PathBuf) -> Self {
        Self {
            directory,
            program: Ok(program.into()),
            engine: Engine::from_environment(),
            key,
        }
    }

    /// The same stacks on the daemon listening on the unix socket at `socket`.
    #[must_use]
    pub fn on_socket<Socket: Into<PathBuf>>(self, socket: Socket) -> Self {
        Self {
            engine: Engine::listening_on(socket),
            ..self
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
    /// The services `compose config` declares for `stack`, one per line, or `None` when it does
    /// not succeed.
    async fn services(&self, stack: &StackName) -> Option<String> {
        let project = format!("aegis-{stack}");
        let directory = self.directory.join("aegis").join(stack.as_str());
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        let program = self.program.as_ref().ok()?;
        let request = ProcessRequest::new(Program::new(program), surroundings)
            .in_directory(directory)
            .arguments(["-p", &project, "-f", "compose.yaml"])
            .arguments(["config", "--services"]);
        let output = TokioRunner::default()
            .execute(&request, LIST_TIMEOUT)
            .await
            .ok()?;
        output
            .exit()
            .succeeded()
            .then(|| String::from_utf8_lossy(output.stdout()).into_owned())
    }

    /// The running containers of `stack`, or `None` when the daemon cannot say.
    async fn containers(&self, stack: &StackName) -> Option<Vec<ContainerInspectResponse>> {
        let project = ProjectName::for_stack(stack).ok()?;
        let filter = Filter::project(&project);
        self.engine.described(&filter, LIST_TIMEOUT).await.ok()
    }

    async fn snapshot(&self, stack: &StackName) -> Option<Snapshot> {
        let services = self.services(stack).await?;
        let containers = self.containers(stack).await?;
        Some(Snapshot {
            services,
            containers,
        })
    }
}

/// Whether `container` is a running one of `service`, healthy where it has a check.
fn runs(container: &ContainerInspectResponse, service: &str) -> bool {
    let own = Inspected::label(container, ONE_OFF_LABEL) != "True";
    let named = Inspected::label(container, engine::SERVICE_LABEL) == service;
    let settled = matches!(Inspected::health(container).as_str(), "none" | "healthy");
    own && named && settled && Inspected::status(container) == "running"
}

/// The services of a stack, one name per line, and its containers.
struct Snapshot {
    services: String,
    containers: Vec<ContainerInspectResponse>,
}

impl Snapshot {
    /// Whether every service has a running (and, with a health check, healthy) container.
    fn all_running(&self) -> bool {
        let wanted: Vec<&str> = self
            .services
            .lines()
            .filter(|name| !name.is_empty())
            .collect();
        let is_up = |name: &&str| self.containers.iter().any(|each| runs(each, name));
        !wanted.is_empty() && wanted.iter().all(is_up)
    }
}

/// The command that removes by hand what [`ComposeStacks::clear_stale`] could not.
fn fix_command(project: &str) -> String {
    format!(
        "docker ps -a --filter label=com.docker.compose.project={project} --filter status=created -q | xargs -r docker rm"
    )
}

fn unremoved(project: &str) -> String {
    let fix = fix_command(project);
    format!("could not remove the stale containers of {project}; run `{fix}` and rerun install")
}

impl ComposeStacks {
    /// Delete every container of `project` that was created and never started.
    async fn remove(&self, project: &ProjectName) -> Option<()> {
        let filter = Filter::project(project)
            .matching("status", "created")
            .including_stopped();
        let listed = self.engine.list(&filter, LIST_TIMEOUT).await.ok()?;
        let identifiers = listed.into_iter().filter_map(|summary| summary.id);
        delete_each(&self.engine, identifiers.collect()).await
    }
}

/// Delete every one of `identifiers`, or `None` when one could not be.
async fn delete_each(engine: &Engine, identifiers: Vec<String>) -> Option<()> {
    let mut removed = Some(());
    for identifier in identifiers {
        let deleted = engine.delete(&identifier, LIST_TIMEOUT).await;
        let deleted = deleted.ok();
        removed = removed.and(deleted);
    }
    removed
}

impl StackRunner for ComposeStacks {
    async fn clear_stale(&self, stack: &StackName) -> Result<(), InstallError> {
        let project = ProjectName::for_stack(stack)
            .map_err(|failure| InstallError::Run(Reason::new(&failure)))?;
        let removed = self.remove(&project).await;
        let failed = || InstallError::Run(Reason::new(&unremoved(&project.to_string())));
        removed.ok_or_else(failed)
    }

    async fn is_running(&self, stack: &StackName) -> Result<bool, InstallError> {
        let snapshot = self.snapshot(stack).await;
        Ok(snapshot.is_some_and(|found| found.all_running()))
    }

    async fn start(&self, stack: &StackName, key: Option<&AuthKey>) -> Result<(), InstallError> {
        let program = self.program.as_ref();
        let program = program.map_err(|missing| InstallError::Run(Reason::new(missing)))?;
        let deploy = request(&self.directory, stack, key).await;
        let deploy = deploy.map_err(InstallError::Run)?;
        let secrets = SecretPorts::new(
            SopsDecrypt::with_key_file(self.key.clone()),
            TmpfsStore::from_environment(),
        );
        let values = HostValues::of_this_user().await;
        let values = values.map_err(|failure| InstallError::Run(Reason::new(&failure)))?;
        let docker = DockerCompose::with_program(program, &self.directory).with_host_values(values);
        let compose = DecryptingCompose::new(docker, secrets, &self.directory);
        let done = compose.converge(&deploy).await;
        // Nothing keeps files behind after `aegis install`: the agent's start-up reconcile writes
        // its own.
        let removed = TmpfsStore::from_environment()
            .discard(deploy.target().project())
            .await;
        done.map_err(|failure| InstallError::Run(failure.reason().clone()))?;
        removed.map_err(|failure| InstallError::Run(Reason::new(&failure)))
    }
}
