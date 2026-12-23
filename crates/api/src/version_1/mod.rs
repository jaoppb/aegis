//! Version 1 of the controller-agent API, served under the `/v1` path prefix.

mod changes;
mod diff;
mod enroll;
mod events;
mod health;
mod markers;
mod nodes;
mod problem;
mod reconcile;
mod restore;
mod served;
mod status;
mod sync;
mod updates;
mod webhook;

pub use changes::{FLEET_CHANGES_PATH, FleetChange};
pub use diff::{
    ComposeText, DiffCommits, DiffComposes, DiffContents, DiffOverrides, Difference,
    DifferenceKind, NodeOverride, REDACTED, STACK_DIFF_PATH, StackDiff, TailnetSource,
    stack_diff_path,
};
pub use enroll::{ENROLLMENTS_PATH, EnrollRequest, EnrollResponse, SidecarVolume};
pub use events::{CURSOR_QUERY, EVENTS_PATH, EventPage, HOST_QUERY, LIMIT_QUERY, RESULT_QUERY};
pub use health::{HEALTH_PATH, Health, Role, VERSION};
pub use markers::{
    HOST_MARKER_PATH, HOST_MARKERS_PATH, MARKER_PATH, MARKERS_PATH, MarkerCause, MarkerKind,
    MarkerListing, MarkerStatus, host_marker_path, host_markers_path, marker_path,
};
pub use nodes::{NODE_GONE, NODE_PATH, node_path};
pub use problem::{PROBLEM_JSON, Problem, ProblemKind};
pub use reconcile::{
    BackupStatus, HOST_STATUS_PATH, MAX_REPLY_BYTES, Punctuality, RECONCILIATIONS_PATH,
    ReconcileRequest, ServiceDrift, ServiceDriftKind, StackState, StackStatus, StatusReport,
    host_status_path,
};
pub use restore::{
    ARCHIVE_PATH, ARCHIVES_PATH, ArchiveListing, DEFAULT_WAIT_SECONDS, MAX_WAIT_SECONDS, Occupancy,
    RESTORATIONS_PATH, Restoration, RestoreOutcome, WAIT_HEADER, archive_path, archives_path,
    restorations_path,
};
pub use served::{Served, ServedNode, ServedRoute};
pub use status::{
    Agent, ApprovalKind, Confirmation, ControllerStatus, Counted, DriftReason, Drifted,
    EVENTS_QUERY, EventResult, EventStatus, FLEET_PATH, HostStatus, InvalidCommit, PendingApproval,
    RefusalReason, Refused, TargetStatus,
};
pub use sync::{HOST_SYNCS_PATH, HostSync, SYNCS_PATH, SyncRequest, SyncResponse, host_syncs_path};
pub use updates::{
    BumpKind, PinHome, PinSidecar, PinSite, PinUpdate, ServiceUpdate, StackBumped, UPDATES_PATH,
    UpdateKind, UpdateOutcome, UpdateSite, UpdatesStatus,
};
pub use webhook::{EVENT_HEADER, MAX_WEBHOOK_BYTES, SIGNATURE_HEADER, WEBHOOKS_PATH};
