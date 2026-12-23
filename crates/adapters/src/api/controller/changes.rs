//! The channel on which the controller announces which parts of the `GET /v1/fleet` answer
//! changed.
//!
//! It is one `watch` value that holds, for each part, the revision of its last change. A
//! subscriber keeps the last revision it saw, so it cannot lag or lose a change: what piles up
//! while it is busy folds into one set, and a writer never waits for it. An announcement carries
//! no payload; a subscriber reads the state itself.

use std::collections::{BTreeMap, BTreeSet, btree_set};

use aegis_domain::HostName;
use tokio::sync::watch;

/// A part of the fleet answer that can change.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum FleetPart {
    /// The target or the notice, which means the whole answer may differ.
    Target,
    /// The status of a host or its drift entries, tag drift included.
    Host(HostName),
    /// The stored events of a host.
    Events(HostName),
    /// The refused requests.
    Refusals,
    /// What the tailnet has not approved, or why it could not be read.
    Approvals,
    /// The web pages the fleet serves.
    Served,
}

/// The parts that changed since a subscriber last waited; never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetParts(BTreeSet<FleetPart>);

impl FleetParts {
    /// The parts, each once.
    pub fn iter(&self) -> btree_set::Iter<'_, FleetPart> {
        self.0.iter()
    }
}

impl<'parts> IntoIterator for &'parts FleetParts {
    type Item = &'parts FleetPart;
    type IntoIter = btree_set::Iter<'parts, FleetPart>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The revision of the whole channel and, for each part, the one of its last change.
#[derive(Debug, Default)]
struct Revisions {
    latest: u64,
    parts: BTreeMap<FleetPart, u64>,
}

impl Revisions {
    fn mark(&mut self, part: FleetPart) {
        self.latest = self.latest.saturating_add(1);
        self.parts.insert(part, self.latest);
    }

    fn since(&self, seen: u64) -> FleetParts {
        let moved = self.parts.iter().filter(|(_, revision)| **revision > seen);
        FleetParts(moved.map(|(part, _)| part.clone()).collect())
    }
}

/// The writing end of the channel.
#[derive(Default)]
pub(super) struct Changes(watch::Sender<Revisions>);

impl Changes {
    /// Say that each of `parts` changed; none says nothing. Call it once the change can be read
    /// and no lock is held.
    pub(super) fn announce<Parts: IntoIterator<Item = FleetPart>>(&self, parts: Parts) {
        let marked = |part| self.0.send_modify(|revisions| revisions.mark(part));
        parts.into_iter().for_each(marked);
    }

    /// A subscription to what changes from now on.
    pub(super) fn subscribe(&self) -> FleetChanges {
        let revisions = self.0.subscribe();
        let seen = revisions.borrow().latest;
        FleetChanges { revisions, seen }
    }
}

/// A subscription to the changes of the fleet answer.
#[derive(Debug)]
pub struct FleetChanges {
    revisions: watch::Receiver<Revisions>,
    seen: u64,
}

impl FleetChanges {
    /// Wait until something changed since the last wait, or since the subscription for the first
    /// one, and say which parts. `None` once the controller's state is gone and every change was
    /// told. Cancelling the wait loses nothing.
    pub async fn changed(&mut self) -> Option<FleetParts> {
        let seen = self.seen;
        let moved = self.revisions.wait_for(|revisions| revisions.latest > seen);
        let revisions = moved.await.ok()?;
        self.seen = revisions.latest;
        Some(revisions.since(seen))
    }
}
