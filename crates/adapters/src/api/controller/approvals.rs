//! What the controller read of the tailnet's approval of advertised routes and exit nodes, and the
//! events for the ones that start to wait.

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use aegis_api::version_1::{ApprovalKind, ControllerStatus, PendingApproval};
use aegis_application::{
    Approval, ApprovalEvent, Approvals, Event, Events, Goal, TailnetCause, TailnetError,
    TailnetEvent, Waiting, Waitings,
};
use aegis_domain::HostName;

use super::{FleetPart, Shared};
use crate::logging::Tracing;
use crate::tailscale::TailscaleApi;

/// How long a read of the tailnet is reused.
const FRESH_FOR: Duration = Duration::from_secs(60);

/// What the tailnet said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Reading {
    /// The nodes that wait for an approval.
    Waiting(Waitings),
    /// The tailnet could not be read.
    Unread(&'static str),
}

/// The last reading and the nodes already reported as waiting.
#[derive(Default)]
pub(super) struct Remembered {
    last: Option<Taken>,
    announced: BTreeSet<Waiting>,
}

struct Taken {
    when: Instant,
    reading: Reading,
}

const fn unread_because(error: &TailnetError) -> &'static str {
    match error.cause() {
        TailnetCause::ScopeMissing | TailnetCause::TagDenied => {
            "tailscale refused the request: does the OAuth client have the devices scope?"
        }
        TailnetCause::CredentialsRejected => {
            "tailscale rejected the OAuth credentials of the controller"
        }
        TailnetCause::RateLimited => "tailscale's rate limit was reached",
        TailnetCause::Unavailable | TailnetCause::Other => "the tailscale API could not be read",
    }
}

/// The reading of a tailnet that could not be read, after saying why on the log.
fn unread(error: &TailnetError) -> Reading {
    Tracing.record(&Event::Tailnet(TailnetEvent::ApprovalsUnread {
        cause: error.cause(),
    }));
    Reading::Unread(unread_because(error))
}

impl Remembered {
    fn fresh(&self) -> Option<Reading> {
        let taken = self.last.as_ref()?;
        let young = taken.when.elapsed() < FRESH_FOR;
        young.then(|| taken.reading.clone())
    }

    /// Whether `reading` says something else than the last one kept; the first one does.
    fn differs(&self, reading: &Reading) -> bool {
        self.last.as_ref().map(|taken| &taken.reading) != Some(reading)
    }

    /// Keep `reading`, and name the nodes that were not waiting before.
    fn keep(&mut self, reading: &Reading) -> Vec<Waiting> {
        self.last = Some(Taken {
            when: Instant::now(),
            reading: reading.clone(),
        });
        let now = waiting_set(reading);
        let fresh = now.difference(&self.announced).cloned().collect();
        self.announced = now;
        fresh
    }
}

/// The nodes `reading` says wait; none when the tailnet was not read.
fn waiting_set(reading: &Reading) -> BTreeSet<Waiting> {
    match reading {
        Reading::Waiting(waitings) => waitings.iter().cloned().collect(),
        Reading::Unread(_) => BTreeSet::new(),
    }
}

fn announce(waiting: &Waiting) {
    Tracing.record(&Event::Approval(ApprovalEvent::Waiting {
        host: waiting.host().clone(),
        stack: waiting.stack().clone(),
        node: waiting.node().clone(),
        kind: waiting.kind(),
    }));
}

impl Shared {
    fn remembered(&self) -> MutexGuard<'_, Remembered> {
        self.memory
            .observed
            .approving
            .remembered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// What the tailnet approved of the advertising nodes of the goal, read at most once a minute.
    /// `None` when the controller has no reader or no commit has loaded.
    pub(super) async fn approvals(&self) -> Option<Reading> {
        approvals_of(self).await
    }

    /// Read the tailnet now, remember the reading and announce the nodes that start to wait.
    async fn reread(&self, reader: &Reader, goal: &Goal) -> Reading {
        let read = reader.waiting(goal.outcome().state()).await;
        let reading = read.map_or_else(|error| unread(&error), Reading::Waiting);
        let mut remembered = self.remembered();
        let changed = remembered.differs(&reading);
        let fresh = remembered.keep(&reading);
        drop(remembered);
        self.changes
            .announce(changed.then_some(FleetPart::Approvals));
        fresh.iter().for_each(announce);
        reading
    }
}

async fn approvals_of(shared: &Shared) -> Option<Reading> {
    let reader = shared.memory.observed.approving.reader()?;
    let goal = shared.book().fleet.goal().cloned()?;
    let kept = shared.remembered().fresh();
    if kept.is_some() {
        return kept;
    }
    Some(shared.reread(reader, &goal).await)
}

/// The reader of the tailnet and what it remembers.
pub(super) type Reader = Approvals<TailscaleApi>;

/// What reads the tailnet, when the controller has the Tailscale client, and what it read last.
#[derive(Default)]
pub(super) struct Approving {
    reader: tokio::sync::OnceCell<Reader>,
    remembered: Mutex<Remembered>,
}

fn pending_of(waiting: &Waiting) -> PendingApproval {
    let kind = match waiting.kind() {
        Approval::Routes => ApprovalKind::Routes,
        Approval::ExitNode => ApprovalKind::ExitNode,
    };
    let (host, stack) = (waiting.host().as_str(), waiting.stack().as_str());
    PendingApproval::new(host, stack, waiting.node().as_str()).of_kind(kind)
}

/// `status` with what the tailnet has not approved, only of `host` when one is given.
pub(super) fn shown(
    status: ControllerStatus,
    reading: Option<Reading>,
    host: Option<&HostName>,
) -> ControllerStatus {
    match reading {
        None => status,
        Some(Reading::Unread(reason)) => status.with_approvals_unread(reason),
        Some(Reading::Waiting(waitings)) => {
            let own = waitings
                .iter()
                .filter(|each| host.is_none_or(|only| each.host() == only));
            status.with_pending_approvals(own.map(pending_of).collect())
        }
    }
}

impl Approving {
    /// The reader, once it was set.
    pub(super) fn reader(&self) -> Option<&Reader> {
        self.reader.get()
    }

    /// Keep `reader`; the first one set stays.
    pub(super) fn set_reader(&self, reader: Reader) {
        drop(self.reader.set(reader));
    }
}

#[cfg(test)]
mod tests {
    use aegis_application::{Placement, Waiting, Waitings};
    use aegis_domain::{NodeLabel, StackName};

    use super::{Approval, HostName, Reading, Remembered};

    fn waiting(node: &str) -> Reading {
        let host = HostName::new("h").unwrap();
        let place = Placement::new(host, StackName::new("web").unwrap());
        let node = NodeLabel::new(node).unwrap();
        let each = Waiting::new(place, node, Approval::ExitNode);
        Reading::Waiting(Waitings::new(vec![each]))
    }

    #[test]
    fn only_a_reading_that_differs_from_the_last_one_is_a_change() {
        let mut remembered = Remembered::default();
        assert!(remembered.differs(&waiting("gate")));
        drop(remembered.keep(&waiting("gate")));
        assert!(!remembered.differs(&waiting("gate")));
        assert!(remembered.differs(&waiting("door")));
        assert!(remembered.differs(&Reading::Waiting(Waitings::default())));
        assert!(remembered.differs(&Reading::Unread("the tailnet could not be read")));
    }
}
