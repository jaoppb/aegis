//! The recovery of reserved stacks whose last apply was cut off.
//!
//! A crash, an out-of-memory kill or a reboot in the middle of `docker compose up` leaves a
//! service container in `Created` under compose's temporary name, or the old container stopped,
//! and nothing started the stack again, or a stack that runs at a commit older than the desired one. [`Recovery`] looks at the reserved stacks a host opted in
//! to and applies the interrupted ones again, at the agent's start and before every reconcile.

use std::future::Future;

use aegis_domain::{
    CommitSha, Deployment, ProjectName, RepoPath, Report, ReservedStacks, StackName,
};

use crate::events::{Event, Events, Quiet, ReconcileEvent};
use crate::reconcile::{Reconcile, ReconcileError};
use crate::source::Reason;

/// The reserved stack that is the agent itself. Applying it hands off to a helper that recreates
/// the agent, so it is recovered after every other stack.
const AGENT: &str = "agent";

/// Whether the last apply of a project reached its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// No container is left half made or stopped.
    Complete,
    /// A container is left in `Created` or stopped: the apply was cut off.
    Interrupted,
    /// The containers run, but the commit recorded as applied is not the desired one.
    Behind,
}

/// How Docker tells whether the apply of a project was cut off.
pub trait Interruptions {
    /// Whether the last apply of `project` reached its end, and the stack is at `commit`.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Docker cannot be asked.
    fn applied(
        &self,
        project: &ProjectName,
        commit: &CommitSha,
    ) -> impl Future<Output = Result<Applied, Reason>> + Send;
}

/// What became of one reserved stack.
enum Attempt {
    /// Nothing to recover.
    Untouched,
    /// The stack was applied again and runs.
    Recovered,
    /// The stack could not be checked or applied again.
    Failed,
}

/// Applies the interrupted reserved stacks again, and reconciles through `Inner`.
#[derive(Debug)]
pub struct Recovery<Inner, Docker, Recorder = Quiet> {
    inner: Inner,
    docker: Docker,
    reserved: ReservedStacks,
    events: Recorder,
}

impl<Inner, Docker> Recovery<Inner, Docker> {
    /// A recovery of the `reserved` stacks: `docker` finds the interrupted ones and `inner`
    /// applies them again. What it does goes unreported until [`Recovery::with_events`].
    #[must_use]
    pub const fn new(inner: Inner, docker: Docker, reserved: ReservedStacks) -> Self {
        Self {
            inner,
            docker,
            reserved,
            events: Quiet,
        }
    }
}

impl<Inner, Docker, Recorder> Recovery<Inner, Docker, Recorder> {
    /// The same recovery that reports what it does to `events`.
    #[must_use]
    pub fn with_events<Next: Events>(self, events: Next) -> Recovery<Inner, Docker, Next> {
        Recovery {
            inner: self.inner,
            docker: self.docker,
            reserved: self.reserved,
            events,
        }
    }

    /// The reserved stacks, the agent's own last.
    fn ordered(&self) -> Vec<StackName> {
        let mut names: Vec<StackName> = self.reserved.iter().cloned().collect();
        names.sort_by_key(|name| name.as_str() == AGENT);
        names
    }
}

impl<Inner, Docker, Recorder> Recovery<Inner, Docker, Recorder>
where
    Inner: Reconcile + Sync,
    Docker: Interruptions + Sync,
    Recorder: Events + Sync,
{
    /// Apply again every reserved stack whose last apply was cut off, at `commit`, each reported
    /// as recovered or failed. A stack that is complete is left alone.
    pub async fn recover(&self, commit: &CommitSha) {
        recover_all(self, commit).await;
    }
}

async fn recover_all<Inner, Docker, Recorder>(
    recovery: &Recovery<Inner, Docker, Recorder>,
    commit: &CommitSha,
) where
    Inner: Reconcile + Sync,
    Docker: Interruptions + Sync,
    Recorder: Events + Sync,
{
    for name in recovery.ordered() {
        let attempt = attempt(recovery, &name, commit).await;
        report(&recovery.events, &name, &attempt);
    }
}

async fn attempt<Inner, Docker, Recorder>(
    recovery: &Recovery<Inner, Docker, Recorder>,
    name: &StackName,
    commit: &CommitSha,
) -> Attempt
where
    Inner: Reconcile + Sync,
    Docker: Interruptions + Sync,
    Recorder: Sync,
{
    let Ok(project) = ProjectName::for_stack(name) else {
        return Attempt::Failed;
    };
    match recovery.docker.applied(&project, commit).await {
        Ok(Applied::Complete) => Attempt::Untouched,
        Ok(Applied::Interrupted | Applied::Behind) => apply(&recovery.inner, name, commit).await,
        Err(_) => Attempt::Failed,
    }
}

async fn apply<Inner: Reconcile + Sync>(
    inner: &Inner,
    name: &StackName,
    commit: &CommitSha,
) -> Attempt {
    let done = inner.reconcile_only(commit.clone(), name.clone()).await;
    match done {
        Ok(report) if runs(&report) => Attempt::Recovered,
        _ => Attempt::Failed,
    }
}

fn report<Recorder: Events>(events: &Recorder, name: &StackName, attempt: &Attempt) {
    let directory = RepoPath::reserved_root().listed(name.as_str());
    let event = match attempt {
        Attempt::Untouched => return,
        Attempt::Recovered => ReconcileEvent::Recovered { directory },
        Attempt::Failed => ReconcileEvent::RecoveryFailed { directory },
    };
    events.record(&Event::Reconcile(event));
}

/// Whether every stack of the report runs.
fn runs(report: &Report) -> bool {
    let mut stacks = report.stacks().iter();
    stacks.all(|stack| matches!(stack.deployment(), Deployment::Running))
}

impl<Inner, Docker, Recorder> Reconcile for Recovery<Inner, Docker, Recorder>
where
    Inner: Reconcile + Sync,
    Docker: Interruptions + Sync,
    Recorder: Events + Sync,
{
    async fn reconcile(&self, commit: CommitSha) -> Result<Report, ReconcileError> {
        self.recover(&commit).await;
        self.inner.reconcile(commit).await
    }

    async fn reconcile_only(
        &self,
        commit: CommitSha,
        stack: StackName,
    ) -> Result<Report, ReconcileError> {
        self.inner.reconcile_only(commit, stack).await
    }
}
