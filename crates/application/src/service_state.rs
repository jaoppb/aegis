//! What state the services of a project are in after a deploy, and the Compose runner that
//! refuses to call a deploy a success while one of them is stuck.

use std::fmt;
use std::future::Future;

use aegis_domain::{ProjectName, ServiceName};

use crate::deploy::{ComposeError, ComposeRunner, DeployRequest};
use crate::source::Reason;

/// The exit code of a container that stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitCode(i32);

impl ExitCode {
    /// The exit code `code`.
    #[must_use]
    pub const fn new(code: i32) -> Self {
        Self(code)
    }

    /// Whether the container ended without error.
    #[must_use]
    pub const fn is_success(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for ExitCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// The state of the container of one service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    /// The container runs.
    Running,
    /// The container was made and never started.
    Created,
    /// The container stopped with an exit code.
    Exited(ExitCode),
    /// The container is dead.
    Dead,
    /// The container keeps restarting.
    Restarting,
    /// The container is paused.
    Paused,
    /// Any other state, such as `removing`.
    Other,
}

impl ServiceState {
    /// Whether a deploy that leaves a service in this state has failed: the service never
    /// started, died, keeps restarting or stopped with an error. A service that ended cleanly is
    /// a finished one-shot job.
    #[must_use]
    pub const fn is_failed(self) -> bool {
        match self {
            Self::Created | Self::Dead | Self::Restarting => true,
            Self::Exited(code) => !code.is_success(),
            Self::Running | Self::Paused | Self::Other => false,
        }
    }
}

impl fmt::Display for ServiceState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Running => formatter.write_str("running"),
            Self::Created => formatter.write_str("created but never started"),
            Self::Exited(code) => write!(formatter, "exited with code {code}"),
            Self::Dead => formatter.write_str("dead"),
            Self::Restarting => formatter.write_str("restarting"),
            Self::Paused => formatter.write_str("paused"),
            Self::Other => formatter.write_str("in an unexpected state"),
        }
    }
}

/// One service and the state of its container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceStatus {
    service: ServiceName,
    state: ServiceState,
}

impl ServiceStatus {
    /// The `service` in `state`.
    #[must_use]
    pub const fn new(service: ServiceName, state: ServiceState) -> Self {
        Self { service, state }
    }

    /// The service.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// The state of its container.
    #[must_use]
    pub const fn state(&self) -> ServiceState {
        self.state
    }

    /// The service and its state, as a sentence.
    #[must_use]
    pub fn reason(&self) -> Reason {
        Reason::new(&format!("service {} is {}", self.service, self.state))
    }
}

/// The state of every service of a project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceStatuses(Vec<ServiceStatus>);

impl ServiceStatuses {
    /// The statuses, one per container.
    #[must_use]
    pub const fn new(statuses: Vec<ServiceStatus>) -> Self {
        Self(statuses)
    }

    /// The statuses.
    #[must_use]
    pub fn as_slice(&self) -> &[ServiceStatus] {
        &self.0
    }

    /// The first service whose state fails a deploy.
    #[must_use]
    pub fn first_failed(&self) -> Option<&ServiceStatus> {
        self.0.iter().find(|status| status.state().is_failed())
    }
}

impl ServiceStatuses {
    /// Nothing when no service failed, else why the first failed one did.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] naming the first service left in a failed state.
    pub fn verdict(&self) -> Result<(), Reason> {
        self.first_failed()
            .map_or(Ok(()), |failed| Err(failed.reason()))
    }
}

impl FromIterator<ServiceStatus> for ServiceStatuses {
    fn from_iter<Source: IntoIterator<Item = ServiceStatus>>(source: Source) -> Self {
        Self(source.into_iter().collect())
    }
}

/// Reads the state of the services of a Compose project.
pub trait ServiceStates {
    /// The state of every container of `project`.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Docker cannot be asked.
    fn states(
        &self,
        project: &ProjectName,
    ) -> impl Future<Output = Result<ServiceStatuses, Reason>> + Send;
}

/// Runs `runner`, then fails the deploy when a service of the stack is left in a failed state,
/// naming the service.
#[derive(Debug)]
pub struct ServiceChecked<Runner, States> {
    runner: Runner,
    states: States,
}

impl<Runner, States> ServiceChecked<Runner, States> {
    /// A runner that deploys with `runner` and reads the services with `states`.
    #[must_use]
    pub const fn new(runner: Runner, states: States) -> Self {
        Self { runner, states }
    }
}

impl<Runner: ComposeRunner + Sync, States: ServiceStates + Sync> ComposeRunner
    for ServiceChecked<Runner, States>
{
    async fn converge(&self, request: &DeployRequest) -> Result<(), ComposeError> {
        self.runner.converge(request).await?;
        let project = request.target().project();
        let statuses = self
            .states
            .states(project)
            .await
            .map_err(ComposeError::new)?;
        statuses.verdict().map_err(ComposeError::new)
    }
}
