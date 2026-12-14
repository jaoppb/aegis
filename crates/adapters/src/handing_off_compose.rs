//! A [`ComposeRunner`] that never recreates the agent from inside the agent: a deploy of the stack
//! the agent itself runs in is handed to a detached helper, and every other deploy runs as usual.

use aegis_application::{ComposeError, ComposeRunner, DeployRequest, Hosting, Reason};

use crate::markers::{Kind, Markers};

/// Runs `runner`, except for the stack of the agent itself, which `host` hands off.
#[derive(Debug)]
pub struct HandingOffCompose<Runner, Host> {
    runner: Runner,
    host: Host,
    markers: Markers,
}

impl<Runner, Host> HandingOffCompose<Runner, Host> {
    /// Run `runner`, and hand the agent's own stack off through `host`. `markers` remembers the
    /// rolled-back commits.
    #[must_use]
    pub const fn new(runner: Runner, host: Host, markers: Markers) -> Self {
        Self {
            runner,
            host,
            markers,
        }
    }
}

impl<Runner, Host> ComposeRunner for HandingOffCompose<Runner, Host>
where
    Runner: ComposeRunner + Sync,
    Host: Hosting + Sync,
{
    async fn converge(&self, request: &DeployRequest) -> Result<(), ComposeError> {
        route(self, request).await
    }
}

/// Deploy `request` through the runner, or hand it off when it is the agent's own stack.
async fn route<Runner, Host>(
    this: &HandingOffCompose<Runner, Host>,
    request: &DeployRequest,
) -> Result<(), ComposeError>
where
    Runner: ComposeRunner + Sync,
    Host: Hosting + Sync,
{
    let own = this.host.project().await.map_err(ComposeError::new)?;
    if own.as_ref() != Some(request.target().project()) {
        return this.runner.converge(request).await;
    }
    refuse_rolled_back(&this.markers, Kind::Handoff, request).await?;
    this.host.hand_off(request).await.map_err(ComposeError::new)
}

/// An error when `request`'s commit was already rolled back, so that the same commit is not
/// deployed again on every poll. `legacy` names the loose file of an older agent that still
/// counts.
///
/// # Errors
///
/// Returns a [`ComposeError`] when the marker of the project names the commit of `request`.
pub async fn refuse_rolled_back(
    markers: &Markers,
    legacy: Kind,
    request: &DeployRequest,
) -> Result<(), ComposeError> {
    let project = request.target().project();
    let Some(marker) = markers.read(project, legacy).await else {
        return Ok(());
    };
    if marker.commit() != request.commit() {
        return Ok(());
    }
    Err(ComposeError::new(Reason::new(&format!(
        "the upgrade to commit {} was rolled back: {}",
        marker.commit(),
        marker.cause()
    ))))
}
