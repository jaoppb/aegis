//! The messages of `GET /v1/fleet/changes`, the stream of what changes in the fleet an operator
//! sees.
//!
//! Each event of the stream holds one [`FleetChange`] as its data. The first one is a
//! [`FleetChange::Snapshot`]; each later one replaces one part of that fleet with the
//! controller's current value, so applying a message twice changes nothing.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::served::Served;
use super::status::{ControllerStatus, Drifted, EventStatus, HostStatus, PendingApproval, Refused};

/// The path of the stream of changes of the fleet, served by the controller to operators: `GET`
/// answers `text/event-stream`, with a [`FleetChange`] as the data of each event.
pub const FLEET_CHANGES_PATH: &str = "/v1/fleet/changes";

/// One message of the stream of changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FleetChange {
    /// The whole fleet: on connect, and when the target or what is wrong with it changes.
    Snapshot {
        /// What `GET /v1/fleet` answers an operator.
        fleet: Box<ControllerStatus>,
    },
    /// One host.
    Host {
        /// Its status.
        status: Box<HostStatus>,
        /// All of its drift entries, tag drift included.
        drift: Vec<Drifted>,
    },
    /// The recent events of one host.
    Events {
        /// The host.
        host: String,
        /// Its newest events, the whole list.
        events: Vec<EventStatus>,
    },
    /// The requests the controller refused.
    Refusals {
        /// All of them.
        refusals: Vec<Refused>,
    },
    /// What the tailnet has not approved.
    Approvals {
        /// The nodes that wait.
        pending_approvals: Vec<PendingApproval>,
        /// Why the tailnet could not be read, when it could not.
        approvals_unread: Option<String>,
    },
    /// The web pages the target's stacks serve.
    Served {
        /// All of them.
        served: Vec<Served>,
    },
}
