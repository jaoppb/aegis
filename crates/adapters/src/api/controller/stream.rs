//! `GET /v1/fleet/changes`: the fleet an operator sees, pushed as server-sent events.
//!
//! The stream opens with a snapshot of the fleet and then sends, for each part the controller
//! announces (see [`super::changes`]), the current value of that part. It subscribes before it
//! reads the state, so no change falls between the two. At most one batch goes out a second: what
//! changes in between folds in the subscription and goes together.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use aegis_api::version_1::{ControllerStatus, FLEET_CHANGES_PATH, FleetChange, HostStatus};
use aegis_domain::HostName;
use axum::Router;
use axum::extract::{RawQuery, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::get;
use futures_util::stream::{self, Stream, StreamExt, unfold};
use tokio::time::{Instant, sleep};

use super::{FleetChanges, FleetPart, FleetParts, Shared, approvals, drift_among, shown_in};
use crate::api::documented::OperatorCalls;

/// The shortest time between two batches of messages.
const GAP: Duration = Duration::from_secs(1);

/// How often an idle stream sends a comment, so a reader can tell it from a broken one.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// The routes of the stream, to be served behind the operator check.
pub(super) fn routes(shared: Arc<Shared>) -> Router {
    Router::new()
        .route(FLEET_CHANGES_PATH, get(changes))
        .with_state(shared)
}

/// What one open stream holds: where the changes come from and the messages not yet sent.
struct Feed {
    shared: Arc<Shared>,
    subscription: Subscription,
    queued: VecDeque<FleetChange>,
}

/// The changes a stream follows, how many events a host shows, and when its last batch was made.
struct Subscription {
    changes: FleetChanges,
    shown: usize,
    batched: Instant,
}

impl Feed {
    /// A feed whose first message is the fleet as it is now.
    async fn open(shared: Arc<Shared>, shown: usize) -> Self {
        let changes = shared.changes.subscribe();
        let snapshot = shared.snapshot_change(shown).await;
        let subscription = Subscription {
            changes,
            shown,
            batched: Instant::now(),
        };
        Self {
            shared,
            subscription,
            queued: VecDeque::from([snapshot]),
        }
    }

    /// Wait out the gap, then queue the messages of what changed.
    async fn gather(&mut self) -> Option<()> {
        sleep(GAP.saturating_sub(self.subscription.batched.elapsed())).await;
        let parts = self.subscription.changes.changed().await?;
        self.subscription.batched = Instant::now();
        let shown = self.subscription.shown;
        self.queued = self.shared.changes_of(&parts, shown).await;
        Some(())
    }
}

/// The next message of `feed`, waiting for a change when none is queued. `None` once the
/// controller is gone.
async fn next_of(feed: &mut Feed) -> Option<FleetChange> {
    if feed.queued.is_empty() {
        feed.gather().await?;
    }
    feed.queued.pop_front()
}

impl Shared {
    async fn snapshot_change(&self, shown: usize) -> FleetChange {
        let fleet = Box::new(self.snapshot(shown).await);
        FleetChange::Snapshot { fleet }
    }

    /// The messages for `parts`: one snapshot when the target is among them, else one a part.
    async fn changes_of(&self, parts: &FleetParts, shown: usize) -> VecDeque<FleetChange> {
        let target = parts.iter().find(|part| **part == FleetPart::Target);
        let others = parts.iter().filter(move |_| target.is_none());
        let each = stream::iter(target.into_iter().chain(others));
        let each = each.then(|part| self.change_of(part, shown));
        each.collect().await
    }

    async fn change_of(&self, part: &FleetPart, shown: usize) -> FleetChange {
        match part {
            FleetPart::Target => self.snapshot_change(shown).await,
            FleetPart::Host(host) => self.host_change(host),
            FleetPart::Events(host) => self.events_change(host, shown).await,
            FleetPart::Refusals => FleetChange::Refusals {
                refusals: self.vigil().refused(None),
            },
            FleetPart::Approvals => self.approvals_change().await,
            FleetPart::Served => self.served_change(),
        }
    }

    fn host_change(&self, host: &HostName) -> FleetChange {
        let book = self.book();
        let status: Box<HostStatus> = Box::new(self.host_status(&book, host));
        let mut drift = drift_among(&book, &[host]);
        drop(book);
        drift.extend(self.tag_drift(Some(host)));
        FleetChange::Host { status, drift }
    }

    async fn events_change(&self, host: &HostName, shown: usize) -> FleetChange {
        FleetChange::Events {
            host: host.as_str().to_owned(),
            events: self.events(Some(host), shown).await,
        }
    }

    async fn approvals_change(&self) -> FleetChange {
        let reading = self.approvals().await;
        let empty = ControllerStatus::new(None, Vec::new());
        let status = approvals::shown(empty, reading, None);
        FleetChange::Approvals {
            pending_approvals: status.pending_approvals().to_vec(),
            approvals_unread: status.approvals_unread().map(str::to_owned),
        }
    }

    fn served_change(&self) -> FleetChange {
        let book = self.book();
        let served = self.served(book.fleet.goal());
        drop(book);
        FleetChange::Served { served }
    }
}

fn messages(feed: Feed) -> impl Stream<Item = Result<Event, axum::Error>> {
    unfold(feed, |mut feed| async move {
        let change = next_of(&mut feed).await?;
        Some((Event::default().json_data(change), feed))
    })
}

/// The changes of the fleet as they happen, for an operator. A request whose `Origin` is not the
/// controller is refused before the stream opens.
#[utoipa::path(
    get,
    path = FLEET_CHANGES_PATH,
    operation_id = "fleet_changes",
    tag = "operator",
    params(("events" = Option<usize>, Query, description = "How many events each host shows.")),
    responses(
        (status = 200, description = "A stream of server-sent events: a snapshot of the fleet, then one message for each part that changes, at most one batch a second, and a comment every 15 seconds.", body = FleetChange, content_type = "text/event-stream"),
        OperatorCalls,
    ),
)]
pub(super) async fn changes(
    State(shared): State<Arc<Shared>>,
    RawQuery(query): RawQuery,
) -> Sse<impl Stream<Item = Result<Event, axum::Error>>> {
    let feed = Feed::open(shared, shown_in(query.as_deref())).await;
    let beat = KeepAlive::new().interval(KEEP_ALIVE);
    Sse::new(messages(feed)).keep_alive(beat)
}
