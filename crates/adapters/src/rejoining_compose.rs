//! A [`ComposeRunner`] that, after a deploy, puts the services of each tailnet node back on the
//! namespace of their sidecar.
//!
//! `docker compose up` leaves a container alone when it is already running, even if its sidecar
//! restarted outside Compose and left it on a dead namespace, so the repair runs after every
//! deploy of a stack that exposes a node.

use aegis_application::{ComposeError, ComposeRunner, DeployRequest, Reason, Rejoin};

/// Runs `runner`, then rejoins the services of every node the stack exposes through `rejoin`.
#[derive(Debug)]
pub struct RejoiningCompose<Runner, Repair> {
    runner: Runner,
    rejoin: Repair,
}

impl<Runner, Repair> RejoiningCompose<Runner, Repair> {
    /// Run `runner`, then repair with `rejoin`.
    #[must_use]
    pub const fn new(runner: Runner, rejoin: Repair) -> Self {
        Self { runner, rejoin }
    }
}

impl<Runner, Repair> ComposeRunner for RejoiningCompose<Runner, Repair>
where
    Runner: ComposeRunner + Sync,
    Repair: Rejoin + Sync,
{
    async fn converge(&self, request: &DeployRequest) -> Result<(), ComposeError> {
        self.runner.converge(request).await?;
        rejoin_nodes(&self.rejoin, request).await
    }
}

/// Rejoin the services of every node the stack of `request` exposes.
async fn rejoin_nodes<Repair: Rejoin + Sync>(
    repair: &Repair,
    request: &DeployRequest,
) -> Result<(), ComposeError> {
    let Some(exposure) = request.target().exposure() else {
        return Ok(());
    };
    for node in exposure.nodes() {
        let hostname = node.hostname();
        let repaired = repair.rejoin(request.target().project(), hostname).await;
        repaired.map_err(|cause| failure(hostname.as_str(), &cause))?;
    }
    Ok(())
}

fn failure(node: &str, cause: &Reason) -> ComposeError {
    ComposeError::new(Reason::new(&format!(
        "cannot rejoin the services of node {node} to its sidecar: {cause}"
    )))
}
