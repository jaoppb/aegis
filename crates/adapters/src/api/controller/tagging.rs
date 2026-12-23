//! The pass that retags devices after each look at the repository: what the last one left drifted,
//! and the events for the nodes that start to.

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use aegis_api::version_1::{DriftReason, Drifted};
use aegis_application::{
    Event, Events, TagDrift, TagDrifts, TagFault, Tagging, TailnetCause, TailnetError, TailnetEvent,
};
use aegis_domain::{HostName, RepoPath};

use super::{FleetPart, Shared};
use crate::logging::Tracing;
use crate::tailscale::TailscaleApi;

/// The pass of the controller.
type Pass = Tagging<TailscaleApi, Tracing>;

/// What the last passes found.
#[derive(Default)]
pub(super) struct Remembered {
    /// The nodes the last pass that read the devices left drifted.
    left: TagDrifts,
    /// Why the last pass could not read the devices, when it could not.
    unread: Option<TailnetCause>,
}

impl Remembered {
    /// Keep what a pass left, and announce the nodes that start to be drifted, or why the devices
    /// cannot be read when that changes. Answers the hosts whose entries of the status differ.
    fn keep(&mut self, pass: Result<TagDrifts, TailnetError>) -> BTreeSet<HostName> {
        match pass {
            Ok(left) => self.keep_left(left),
            Err(error) => self.keep_unread(error.cause()),
        }
    }

    fn keep_left(&mut self, left: TagDrifts) -> BTreeSet<HostName> {
        left.iter()
            .filter(|each| !self.knows(each))
            .for_each(announce);
        let before = std::mem::replace(&mut self.left, left);
        self.unread = None;
        differing(&before, &self.left)
    }

    /// The entries stay, so no host's differ.
    fn keep_unread(&mut self, cause: TailnetCause) -> BTreeSet<HostName> {
        let changed = self.unread.replace(cause) != Some(cause);
        let event = Event::Tailnet(TailnetEvent::DevicesUnread { cause });
        changed.then(|| Tracing.record(&event));
        BTreeSet::new()
    }

    /// Whether `drifted` was already left drifted for the same kind of reason.
    fn knows(&self, drifted: &TagDrift) -> bool {
        self.left.iter().any(|known| alike(known, drifted))
    }
}

/// The hosts whose entries of the status are not the same in `before` and `after`.
fn differing(before: &TagDrifts, after: &TagDrifts) -> BTreeSet<HostName> {
    let hosts = before.iter().chain(after.iter()).map(TagDrift::host);
    let changed = hosts.filter(|host| entries(before, Some(host)) != entries(after, Some(host)));
    changed.cloned().collect()
}

fn alike(known: &TagDrift, drifted: &TagDrift) -> bool {
    known.host() == drifted.host()
        && known.node() == drifted.node()
        && reason_of(known.fault()) == reason_of(drifted.fault())
}

fn announce(drifted: &TagDrift) {
    let (host, stack) = (drifted.host().clone(), drifted.stack().clone());
    let node = drifted.node().clone();
    let event = match drifted.fault() {
        TagFault::NotAllowed => TailnetEvent::TagsNotAllowed { host, stack, node },
        TagFault::NotApplied(cause) => TailnetEvent::RetagFailed {
            host,
            stack,
            node,
            cause,
        },
    };
    Tracing.record(&Event::Tailnet(event));
}

const fn reason_of(fault: TagFault) -> DriftReason {
    match fault {
        TagFault::NotAllowed => DriftReason::TagsNotAllowed,
        TagFault::NotApplied(_) => DriftReason::TagsNotApplied,
    }
}

fn entry_of(drifted: &TagDrift) -> Drifted {
    let host = drifted.host().as_str();
    let root = RepoPath::hosts_root().listed(host);
    let directory = root.listed(drifted.stack().as_str());
    let declared = drifted.declared().iter().map(ToString::to_string).collect();
    let actual = drifted.carried().iter().cloned().collect();
    Drifted::new(host, reason_of(drifted.fault()))
        .of_stack(directory.to_string())
        .of_node(drifted.node().as_str())
        .with_tags(declared, actual)
}

/// What retags, when the controller has the Tailscale client, and what it left last.
#[derive(Default)]
pub(super) struct Retagging {
    pass: tokio::sync::OnceCell<Pass>,
    remembered: Mutex<Remembered>,
}

impl Retagging {
    /// Retag with `tagging`; the first one set stays.
    pub(super) fn set_tagging(&self, tagging: Tagging<TailscaleApi>) {
        drop(self.pass.set(tagging.with_events(Tracing)));
    }
}

impl Shared {
    fn retagged(&self) -> MutexGuard<'_, Remembered> {
        self.memory
            .observed
            .retagging
            .remembered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Retag the devices that differ from the goal. Nothing happens without a Tailscale client or
    /// before a commit has loaded.
    pub(super) async fn retag(&self) {
        retag_from(self).await;
    }

    /// The nodes the last pass left drifted, only of `host` when one is given.
    pub(super) fn tag_drift(&self, host: Option<&HostName>) -> Vec<Drifted> {
        entries(&self.retagged().left, host)
    }
}

async fn retag_from(shared: &Shared) {
    let Some(pass) = shared.memory.observed.retagging.pass.get() else {
        return;
    };
    let Some(goal) = shared.book().fleet.goal().cloned() else {
        return;
    };
    let left = pass.converge(goal.outcome().state()).await;
    let changed = shared.retagged().keep(left);
    let parts = changed.into_iter().map(FleetPart::Host);
    shared.changes.announce(parts);
}

fn entries(drifts: &TagDrifts, host: Option<&HostName>) -> Vec<Drifted> {
    let left = drifts.iter();
    let own = left.filter(|each| host.is_none_or(|only| each.host() == only));
    own.map(entry_of).collect()
}
