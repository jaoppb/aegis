//! A [`ComposeRunner`] that never recreates the agent from inside the agent: a deploy of the stack
//! the agent itself runs in is handed to a detached helper, and every other deploy runs as usual.

use std::path::{Path, PathBuf};

use aegis_application::{ComposeError, ComposeRunner, DeployRequest, Hosting, Reason};

/// The file in the git directory of the checkout that remembers the commit a helper rolled back.
/// The git directory is never cleaned by a checkout, and the helper shares it with the agent.
const MARKER: &str = ".git/aegis-handoff-failed";

/// Where the helper writes down a rolled-back commit, and the agent reads it.
#[must_use]
pub fn marker_path(checkout: &Path) -> PathBuf {
    checkout.join(MARKER)
}

/// Runs `runner`, except for the stack of the agent itself, which `host` hands off.
#[derive(Debug)]
pub struct HandingOffCompose<Runner, Host> {
    runner: Runner,
    host: Host,
    checkout: PathBuf,
}

impl<Runner, Host> HandingOffCompose<Runner, Host> {
    /// Run `runner`, and hand the agent's own stack off through `host`. The checkout at
    /// `checkout` holds the memory of rolled-back commits.
    #[must_use]
    pub fn new<Directory: Into<PathBuf>>(runner: Runner, host: Host, checkout: Directory) -> Self {
        Self {
            runner,
            host,
            checkout: checkout.into(),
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
    refuse_rolled_back(&marker_path(&this.checkout), request).await?;
    this.host.hand_off(request).await.map_err(ComposeError::new)
}

/// An error when the helper already rolled back `request`'s commit, so that the same commit is
/// not handed off again on every poll. The `marker` file holds the commit and the reason.
///
/// # Errors
///
/// Returns a [`ComposeError`] when `marker` names the commit of `request`.
pub async fn refuse_rolled_back(
    marker: &Path,
    request: &DeployRequest,
) -> Result<(), ComposeError> {
    let marker = tokio::fs::read_to_string(marker).await;
    let text = marker.unwrap_or_default();
    let (commit, reason) = text.split_once('\n').unwrap_or((text.as_str(), ""));
    if commit.trim() != request.commit().as_str() {
        return Ok(());
    }
    Err(ComposeError::new(Reason::new(&format!(
        "the upgrade to commit {commit} was rolled back: {}",
        reason.trim()
    ))))
}
