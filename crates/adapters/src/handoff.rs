//! The helper the agent starts to upgrade its own stack: `aegis-agent handoff --project <p>
//! --directory <d> --commit <c> --checkout <path> --state <path> [--built <service>]...`. It runs [`Upgrade`]
//! and writes down a rolled-back commit, so the agent does not try it again.

use std::path::PathBuf;

use aegis_application::{BuiltServices, DeployRequest, Reason, Target, Upgrade, Upgraded};
use aegis_domain::{CommitSha, ProjectName, RepoPath, ServiceName, ValueError};

use crate::docker_containers::DockerContainers;
use crate::host_values::{HostValueError, HostValues};
use crate::markers::{Kind, Marker, Markers};
use crate::{DockerCompose, TokioClock};

/// The helper could not upgrade the stack.
#[derive(Debug, thiserror::Error)]
pub enum HandoffError {
    /// The arguments are not those the agent passes.
    #[error("invalid arguments: {0}")]
    Arguments(String),
    /// The `AEGIS_HOST_*` variables the agent passed on are invalid.
    #[error("invalid host values: {0}")]
    HostValues(HostValueError),
    /// The async runtime could not be built.
    #[error("cannot start the async runtime: {0}")]
    Runtime(std::io::Error),
    /// Docker could not be asked or the previous images could not be put back.
    #[error("the upgrade failed: {0}")]
    Failed(Reason),
    /// The new containers were not healthy and the previous images run again.
    #[error("the upgrade was rolled back: {0}")]
    RolledBack(Reason),
}

/// The arguments of the helper, parsed.
struct Arguments {
    request: DeployRequest,
    markers: Markers,
    checkout: PathBuf,
}

fn invalid(cause: &impl std::fmt::Display) -> HandoffError {
    HandoffError::Arguments(cause.to_string())
}

fn value_of(arguments: &[String], flag: &str) -> Result<String, HandoffError> {
    let position = arguments.iter().position(|each| each == flag);
    let value = position.and_then(|index| arguments.get(index.saturating_add(1)));
    value
        .cloned()
        .ok_or_else(|| invalid(&format!("{flag} is missing")))
}

fn built_of(arguments: &[String]) -> Result<BuiltServices, ValueError> {
    let flags = arguments
        .iter()
        .enumerate()
        .filter(|(_, each)| *each == "--built");
    let values = flags.filter_map(|(index, _)| arguments.get(index.saturating_add(1)));
    values.map(ServiceName::new).collect()
}

impl Arguments {
    fn parse(arguments: &[String]) -> Result<Self, HandoffError> {
        let project = ProjectName::parse(&value_of(arguments, "--project")?)
            .ok_or_else(|| invalid(&"--project is not a project name"))?;
        let directory =
            RepoPath::new(value_of(arguments, "--directory")?).map_err(|error| invalid(&error))?;
        let commit =
            CommitSha::new(value_of(arguments, "--commit")?).map_err(|error| invalid(&error))?;
        let built = built_of(arguments).map_err(|error| invalid(&error))?;
        let target = Target::new(project, directory);
        Ok(Self {
            request: DeployRequest::new(target, commit, built),
            markers: Markers::new(value_of(arguments, "--state")?),
            checkout: PathBuf::from(value_of(arguments, "--checkout")?),
        })
    }
}

async fn upgrade(arguments: Arguments) -> Result<(), HandoffError> {
    let markers = arguments.markers;
    let checkout = arguments.checkout;
    let values = HostValues::from_environment().map_err(HandoffError::HostValues)?;
    let compose = DockerCompose::new(&checkout).with_host_values(values);
    let containers = DockerContainers::new(&checkout);
    let upgrade = Upgrade::new(compose, containers, TokioClock);
    let project = arguments.request.target().project();
    let upgraded = upgrade
        .run(&arguments.request)
        .await
        .map_err(HandoffError::Failed)?;
    let Upgraded::RolledBack(reason) = upgraded else {
        markers.clear(project).await;
        markers
            .record_applied(project, arguments.request.commit())
            .await;
        return Ok(());
    };
    let commit = arguments.request.commit().clone();
    let marker = Marker::new(project.clone(), commit, Kind::Handoff);
    markers.write(&marker).await;
    Err(HandoffError::RolledBack(reason))
}

/// Run the helper with the `arguments` that follow `handoff`.
///
/// # Errors
///
/// Returns a [`HandoffError`] when the arguments are invalid, the upgrade cannot be carried out
/// or it was rolled back.
pub fn handoff_from_arguments(arguments: &[String]) -> Result<(), HandoffError> {
    let parsed = Arguments::parse(arguments)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(HandoffError::Runtime)?;
    runtime.block_on(upgrade(parsed))
}
