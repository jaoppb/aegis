//! Looks at the repository: fetches the newest commit, loads and validates it.

use aegis_domain::{RepoPath, Violation, Violations};

use crate::commit_files::CommitFiles;
use crate::deploy::Upstream;
use crate::events::{Count, Event, Events, LookEvent, Quiet};
use std::future::Future;

use crate::fleet::{Goal, Invalid, Observation};
use crate::outcome::Outcome;
use crate::reconcile::Repository;
use crate::source::Reason;
use aegis_domain::CommitSha;

/// Looks at the repository and says what it found.
pub trait Observe {
    /// Fetch the newest commit and load it.
    fn observe(&self) -> impl Future<Output = Observation> + Send;
}

impl<Looker: Observe + Send + Sync> Observe for std::sync::Arc<Looker> {
    fn observe(&self) -> impl Future<Output = Observation> + Send {
        (**self).observe()
    }
}

impl<Up: Upstream + Sync, Recorder: Events + Sync> Observe for Poller<Up, Recorder> {
    fn observe(&self) -> impl Future<Output = Observation> + Send {
        Self::observe(self)
    }
}

impl<Looker: CommitFiles + Send + Sync> CommitFiles for std::sync::Arc<Looker> {
    fn file_at(
        &self,
        commit: &CommitSha,
        path: &RepoPath,
    ) -> impl Future<Output = Result<String, Reason>> + Send {
        (**self).file_at(commit, path)
    }
}

impl<Up: CommitFiles + Sync, Recorder: Sync> CommitFiles for Poller<Up, Recorder> {
    fn file_at(
        &self,
        commit: &CommitSha,
        path: &RepoPath,
    ) -> impl Future<Output = Result<String, Reason>> + Send {
        self.upstream.file_at(commit, path)
    }
}

/// Follows the remote branch and reads each new commit.
#[derive(Debug)]
pub struct Poller<Up, Recorder = Quiet> {
    upstream: Up,
    repository: Repository,
    events: Recorder,
}

impl<Up> Poller<Up> {
    /// A poller that fetches through `upstream` and reads the checkout through `repository`. What
    /// it finds goes unreported until [`Poller::with_events`].
    #[must_use]
    pub const fn new(upstream: Up, repository: Repository) -> Self {
        Self {
            upstream,
            repository,
            events: Quiet,
        }
    }
}

impl<Up, Recorder> Poller<Up, Recorder> {
    /// The same poller that reports what each look finds to `events`.
    #[must_use]
    pub fn with_events<Next: Events>(self, events: Next) -> Poller<Up, Next> {
        Poller {
            upstream: self.upstream,
            repository: self.repository,
            events,
        }
    }
}

impl<Up: Upstream + Sync, Recorder: Events + Sync> Poller<Up, Recorder> {
    /// Fetch the newest commit and load it. A commit with rejected stacks is still a goal: only a
    /// tree that cannot be read at all is unloadable.
    pub async fn observe(&self) -> Observation {
        let observation = match self.upstream.advance().await {
            Ok(commit) => self.load(commit),
            Err(error) => Observation::Unreachable(Reason::new(&error)),
        };
        self.events.record(&Event::Look(found(&observation)));
        observation
    }

    fn load(&self, commit: CommitSha) -> Observation {
        let outcome = self.repository.load();
        match unreadable_roots(&outcome) {
            Some(violations) => Observation::Unloadable(Invalid::new(commit, violations)),
            None => Observation::Loaded(Goal::new(commit, outcome)),
        }
    }
}

/// What a look found, as the event that reports it.
fn found(observation: &Observation) -> LookEvent {
    match observation {
        Observation::Loaded(goal) => LookEvent::Loaded {
            commit: goal.commit().clone(),
            rejected: Count::new(goal.outcome().rejected().len()),
        },
        Observation::Unloadable(invalid) => LookEvent::Unloadable {
            commit: invalid.commit().clone(),
            violations: Count::new(invalid.violations().len()),
        },
        Observation::Unreachable(_) => LookEvent::Unreachable,
    }
}

/// The violations of the `hosts` and `aegis` directories themselves, when either is unreadable.
fn unreadable_roots(outcome: &Outcome) -> Option<Violations> {
    let roots = [RepoPath::hosts_root(), RepoPath::reserved_root()];
    let rejections = outcome.rejected().iter();
    let at_root = rejections.filter(|rejection| roots.contains(rejection.directory()));
    let found: Vec<Violation> = at_root
        .flat_map(|rejection| rejection.violations().iter().cloned())
        .collect();
    (!found.is_empty()).then(|| Violations::new(found))
}
