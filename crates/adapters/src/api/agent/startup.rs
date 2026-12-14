//! The reconcile an agent runs once when it starts.

use std::sync::Arc;
use std::time::Instant;

use aegis_application::Reconcile;
use aegis_domain::CommitSha;

use tracing::Instrument;

use super::{Agent, presented, take_turn};
use crate::api::ApiClient;

/// Reconcile the host at `commit` once, as the controller would, and report the outcome.
pub(super) async fn announce<Run>(agent: Arc<Agent<Run>>, commit: CommitSha)
where
    Run: Reconcile + Send + Sync + 'static,
{
    let started = Instant::now();
    let span = tracing::info_span!("reconcile", commit = %commit);
    let worker = Arc::clone(&agent);
    let task = tokio::spawn(take_turn(worker, commit, None).instrument(span));
    let Ok(Ok(done)) = task.await else {
        return;
    };
    let report = presented(&agent, &done, started).await;
    agent.controller.report_status(&report).await.ok();
}

/// Reconcile once at `commit` and report to `controller`, as an agent does when it starts.
///
/// For a test or an agent wired by hand: [`serve_agent_from_env`](super::serve_agent_from_env)
/// does it by itself, sharing its reconcile lock.
pub async fn reconcile_at_start<Run>(reconciler: Run, controller: ApiClient, commit: CommitSha)
where
    Run: Reconcile + Send + Sync + 'static,
{
    let agent = Agent {
        reconciler,
        controller,
        turn: Arc::new(tokio::sync::Mutex::new(())),
        upkeep: None,
    };
    announce(Arc::new(agent), commit).await;
}
