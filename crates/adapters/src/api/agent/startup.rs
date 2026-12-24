//! The reconcile an agent runs when it starts.
//!
//! It runs again, after a growing pause, while a stack fails: after a reboot the decrypted files
//! are gone and only a deploy brings them back, and what a deploy needs (Docker, the network, the
//! controller that enrols a sidecar) may not be up yet.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aegis_application::Reconcile;
use aegis_domain::{CommitSha, Deployment, Report};

use tracing::Instrument;

use super::{Agent, presented};
use crate::GitCheckout;
use crate::api::ApiClient;

/// The pauses between attempts, five minutes in total.
const PAUSES: [u64; 6] = [5, 10, 20, 40, 80, 145];

/// Where an attempt takes its commit from.
#[derive(Debug, Clone)]
enum Head {
    Commit(CommitSha),
    Checkout(GitCheckout),
}

/// What the reconcile at start-up converges to, and how long it waits before each new attempt.
#[derive(Debug, Clone)]
pub struct StartUp {
    head: Head,
    pauses: Vec<Duration>,
}

impl StartUp {
    /// Reconcile at `commit`.
    #[must_use]
    pub fn pinned(commit: CommitSha) -> Self {
        Self::from(Head::Commit(commit))
    }

    /// Reconcile at the commit `checkout` is at when each attempt starts, so one the controller
    /// moved it to in between is never undone.
    pub(super) fn following(checkout: GitCheckout) -> Self {
        Self::from(Head::Checkout(checkout))
    }

    /// The same start-up that waits `pauses` between its attempts, one attempt more than pauses.
    #[must_use]
    pub fn with_pauses(self, pauses: Vec<Duration>) -> Self {
        Self { pauses, ..self }
    }

    async fn commit(&self) -> Option<CommitSha> {
        match &self.head {
            Head::Commit(commit) => Some(commit.clone()),
            Head::Checkout(checkout) => checkout.head().await.ok(),
        }
    }
}

impl From<Head> for StartUp {
    fn from(head: Head) -> Self {
        let pauses = PAUSES.map(Duration::from_secs).to_vec();
        Self { head, pauses }
    }
}

/// Whether no stack of `report` failed to come up.
fn converged(report: &Report) -> bool {
    let stacks = report.stacks().iter();
    stacks
        .map(aegis_domain::StackReport::deployment)
        .all(|deployment| !matches!(deployment, Deployment::Failed(_)))
}

/// Reconcile the host once, as the controller would, report the outcome and say whether to stop.
async fn attempt<Run>(agent: &Agent<Run>, start: &StartUp) -> bool
where
    Run: Reconcile + Send + Sync + 'static,
{
    let started = Instant::now();
    let turn = agent.turn.lock().await;
    let Some(commit) = start.commit().await else {
        tracing::warn!("the checkout has no commit to reconcile at start-up");
        return true;
    };
    let span = tracing::info_span!("reconcile", commit = %commit);
    let done = agent.reconciler.reconcile(commit).instrument(span).await;
    drop(turn);
    let Ok(done) = done else {
        tracing::warn!("the checkout could not move to the commit");
        return false;
    };
    let report = presented(agent, &done, started).await;
    agent.controller.report_status(&report).await.ok();
    converged(&done)
}

/// Reconcile until every stack is up or the pauses of `start` are spent.
pub(super) async fn announce<Run>(agent: Arc<Agent<Run>>, start: StartUp)
where
    Run: Reconcile + Send + Sync + 'static,
{
    let mut pauses = start.pauses.iter();
    let mut done = attempt(&agent, &start).await;
    while let Some(pause) = pauses.next().filter(|_| !done) {
        tokio::time::sleep(*pause).await;
        done = attempt(&agent, &start).await;
    }
}

/// Reconcile as `start` says and report to `controller`, as an agent does when it starts.
///
/// For a test or an agent wired by hand: [`serve_agent_from_env`](super::serve_agent_from_env)
/// does it by itself, sharing its reconcile lock.
pub async fn reconcile_at_start<Run>(reconciler: Run, controller: ApiClient, start: StartUp)
where
    Run: Reconcile + Send + Sync + 'static,
{
    let agent = Agent {
        reconciler,
        controller,
        turn: Arc::new(tokio::sync::Mutex::new(())),
        upkeep: None,
    };
    announce(Arc::new(agent), start).await;
}
