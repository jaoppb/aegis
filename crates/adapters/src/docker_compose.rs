//! The `docker-compose` CLI adapter of the [`ComposeRunner`] port.
//!
//! Every deploy pins the stack's own `compose.yaml` with `-f`, so Compose never merges a
//! `compose.override.yaml` or reads `compose.yml` or `docker-compose.yml` from the stack directory.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::{
    ComposeError, ComposeRunner, DeployRequest, Environment, Execute, ProcessOutput,
    ProcessRequest, Program, Reason, Surroundings, Teardown,
};
use aegis_domain::ProjectName;

use crate::cli;
use crate::compose_program::compose_program_or_name;
use crate::host_values::HostValues;
use crate::tokio_runtime::TokioRunner;

/// How long one deploy may take; builds are slow.
const COMPOSE_TIMEOUT: Duration = Duration::from_mins(30);

/// The one compose file a stack is deployed from.
pub const COMPOSE_FILE: &str = "compose.yaml";

/// Runs `docker-compose` against the local Docker daemon, rootless or rootful: the socket comes
/// from the inherited `DOCKER_HOST`.
#[derive(Debug, Clone)]
pub struct DockerCompose<Run = TokioRunner> {
    program: String,
    checkout: PathBuf,
    runner: Run,
    values: HostValues,
}

impl DockerCompose {
    /// Deploy stacks of the checkout at `checkout` with the `docker-compose` of this host.
    #[must_use]
    pub fn new<Checkout: Into<PathBuf>>(checkout: Checkout) -> Self {
        Self::with_program(compose_program_or_name(), checkout)
    }

    /// Deploy stacks of the checkout at `checkout` with the `program` executable.
    #[must_use]
    pub fn with_program<Name: Into<String>, Directory: Into<PathBuf>>(
        program: Name,
        checkout: Directory,
    ) -> Self {
        Self::with_runner(program, checkout, TokioRunner::default())
    }
}

impl<Run> DockerCompose<Run> {
    /// Deploy stacks of the checkout at `checkout` with the `program` executable, run by
    /// `runner`.
    #[must_use]
    pub fn with_runner<Name: Into<String>, Directory: Into<PathBuf>>(
        program: Name,
        checkout: Directory,
        runner: Run,
    ) -> Self {
        Self {
            program: program.into(),
            checkout: checkout.into(),
            runner,
            values: HostValues::none(),
        }
    }

    /// Hand the host `values` to every `docker-compose` run, as the `AEGIS_HOST_*` variables a
    /// stack interpolates.
    #[must_use]
    pub fn with_host_values(mut self, values: HostValues) -> Self {
        self.values = values;
        self
    }

    fn request(&self, request: &DeployRequest) -> ProcessRequest {
        let directory = self.checkout.join(request.target().directory().as_str());
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        let process = ProcessRequest::new(Program::new(&self.program), surroundings);
        let process = with_host_values(process, &self.values);
        with_variables(process, request.extras().environment())
            .in_directory(directory)
            .arguments(arguments(request))
            .input(build_tags(request))
    }
}

/// The arguments: `[--env-file <dotenv>] -p <project> -f compose.yaml [-f <extra>]...
/// [-f -] up -d --build`. The `-f -` override that tags built images reads its YAML from stdin.
fn arguments(request: &DeployRequest) -> Vec<String> {
    let project = request.target().project().to_string();
    let mut arguments = Vec::new();
    if let Some(dotenv) = request.extras().dotenv() {
        arguments.extend(["--env-file".to_owned(), dotenv.to_string()]);
    }
    arguments.extend(["-p".to_owned(), project]);
    arguments.extend(["-f".to_owned(), COMPOSE_FILE.to_owned()]);
    for file in request.extras().files().as_slice() {
        arguments.extend(["-f".to_owned(), file.to_string()]);
    }
    if !request.built().as_slice().is_empty() {
        arguments.extend(["-f".to_owned(), "-".to_owned()]);
    }
    arguments.extend(["up", "-d", "--build"].map(str::to_owned));
    arguments
}

/// The override that adds a commit tag to every service built from the repository.
fn build_tags(request: &DeployRequest) -> String {
    let project = request.target().project();
    let commit = request.commit();
    let services = request.built().as_slice().iter();
    let entries = services.map(|service| {
        let image = format!(
            "{project}-{}:{commit}",
            service.as_str().to_ascii_lowercase()
        );
        format!("  {service}:\n    build:\n      tags:\n        - \"{image}\"\n")
    });
    format!("services:\n{}", entries.collect::<String>())
}

/// `process` with every injected variable set.
fn with_variables(process: ProcessRequest, environment: &Environment) -> ProcessRequest {
    let variables = environment.variables().iter();
    variables.fold(process, |process, (name, value)| {
        process.variable(name, value)
    })
}

/// `process` with every host variable set.
fn with_host_values(process: ProcessRequest, values: &HostValues) -> ProcessRequest {
    values
        .variables()
        .iter()
        .fold(process, |process, (name, value)| {
            process.variable(name, value)
        })
}

/// Redact every injected value from `text`.
fn redact(text: &str, environment: &Environment) -> String {
    let values = environment.variables().values();
    let secret = values.filter(|value| !value.is_empty());
    secret.fold(text.to_owned(), |clean, value| clean.replace(value, "***"))
}

fn failure(output: &ProcessOutput, environment: &Environment) -> Reason {
    let stderr = String::from_utf8_lossy(output.stderr());
    let message = redact(&stderr, environment);
    Reason::new(&format!(
        "docker-compose exited with {}: {}",
        output.exit(),
        message.trim()
    ))
}

impl<Run: Execute> DockerCompose<Run> {
    async fn run(&self, request: &DeployRequest) -> Result<(), Reason> {
        let process = self.request(request);
        let output = self.runner.execute(&process, COMPOSE_TIMEOUT).await?;
        let failed = || failure(&output, request.extras().environment());
        output.exit().succeeded().then_some(()).ok_or_else(failed)
    }
}

impl<Run: Execute> ComposeRunner for DockerCompose<Run> {
    async fn converge(&self, request: &DeployRequest) -> Result<(), ComposeError> {
        self.run(request).await.map_err(ComposeError::new)
    }
}

/// How long a `down` may take.
const DOWN_TIMEOUT: Duration = Duration::from_mins(5);

impl<Run: Execute> Teardown for DockerCompose<Run> {
    async fn down(&self, project: &ProjectName) -> Result<(), Reason> {
        let surroundings = Surroundings::only(&cli::COMPOSE_INHERITED);
        let request = ProcessRequest::new(Program::new(&self.program), surroundings);
        let request =
            request
                .in_directory(&self.checkout)
                .arguments(["-p", project.as_str(), "down"]);
        let output = self.runner.execute(&request, DOWN_TIMEOUT).await?;
        let stderr = String::from_utf8_lossy(output.stderr());
        let failed = Reason::new(&format!(
            "docker-compose exited with {}: {}",
            output.exit(),
            stderr.trim()
        ));
        output.exit().succeeded().then_some(()).ok_or(failed)
    }
}
