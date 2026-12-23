//! The answer of `GET /v1/fleet`, served by the controller: the commit every host should be at,
//! what is wrong with the newest commit, and what each host reported.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::reconcile::{ServiceDrift, StackStatus, StatusReport};
use super::served::Served;

/// The path of the fleet resource, served by the controller: `GET` answers with a
/// [`ControllerStatus`](super::ControllerStatus), the whole fleet for an operator and the caller's
/// own host for an agent.
pub const FLEET_PATH: &str = "/v1/fleet";

/// The query parameter of `GET /v1/fleet` that sets how many recent events each host shows:
/// `?events=5` is the default, and `0` shows none.
pub const EVENTS_QUERY: &str = "events";

/// A commit whose tree could not be read at all, so the last good commit stays in force.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InvalidCommit {
    commit: String,
    details: Vec<String>,
}

impl InvalidCommit {
    /// `commit` could not be read, for `details`.
    #[must_use]
    pub fn new<Commit: Into<String>>(commit: Commit, details: Vec<String>) -> Self {
        Self {
            commit: commit.into(),
            details,
        }
    }

    /// The unreadable commit.
    #[must_use]
    pub fn commit(&self) -> &str {
        &self.commit
    }

    /// Why its tree cannot be read.
    #[must_use]
    pub fn details(&self) -> &[String] {
        &self.details
    }
}

/// The commit the hosts should be at, and the stacks it holds that no agent will deploy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TargetStatus {
    commit: String,
    rejected: Vec<StackStatus>,
}

impl TargetStatus {
    /// The target `commit` with its `rejected` stacks.
    #[must_use]
    pub fn new<Commit: Into<String>>(commit: Commit, rejected: Vec<StackStatus>) -> Self {
        Self {
            commit: commit.into(),
            rejected,
        }
    }

    /// The commit.
    #[must_use]
    pub fn commit(&self) -> &str {
        &self.commit
    }

    /// The stacks that were rejected, each with its violations.
    #[must_use]
    pub fn rejected(&self) -> &[StackStatus] {
        &self.rejected
    }
}

/// Whether the controller has an agent address for a host. A host of the repository without one
/// is never told to reconcile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    /// The controller knows where the agent listens.
    Mapped,
    /// The repository declares the host, but the controller has no address for it.
    Unmapped,
}

/// Whether a host reported the target commit. On the wire it is the string `"confirmed"` or
/// `"pending"`, or `{"failing": "<reason>"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Confirmation {
    /// The host reported the target commit.
    Confirmed,
    /// The host has not reported the target commit yet.
    Pending,
    /// The last call to the host's agent failed, for this reason, and is retried every poll.
    Failing(String),
}

/// One host: whether the controller can reach an agent for it, whether it confirmed the target and
/// what it last reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostStatus {
    host: String,
    agent: Agent,
    confirmation: Confirmation,
    report: Option<StatusReport>,
}

impl HostStatus {
    /// The status of `host`, with no report yet.
    #[must_use]
    pub fn new<Host: Into<String>>(host: Host, agent: Agent, confirmation: Confirmation) -> Self {
        Self {
            host: host.into(),
            agent,
            confirmation,
            report: None,
        }
    }

    /// The same status with the last `report` of the host, for any commit.
    #[must_use]
    pub fn with_report(self, report: StatusReport) -> Self {
        Self {
            report: Some(report),
            ..self
        }
    }

    /// The host.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Whether the controller has an agent address for the host.
    #[must_use]
    pub const fn agent(&self) -> Agent {
        self.agent
    }

    /// Whether the host reported the target commit.
    #[must_use]
    pub const fn confirmation(&self) -> &Confirmation {
        &self.confirmation
    }

    /// The last report of the host, for any commit.
    #[must_use]
    pub const fn report(&self) -> Option<&StatusReport> {
        self.report.as_ref()
    }
}

/// Why the controller refused a request an agent made for a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// The agent asked for more keys than the limit allows in the window.
    RateLimited,
    /// The desired state does not place the stack on the host, or the stack does not expose a
    /// service with that hostname.
    NotPlaced,
    /// The tags asked for are not exactly the tags of the node: its own `tags`,
    /// else the stack's.
    WrongTags,
    /// The agent asked to delete a node the desired state does not allow to delete: no purged
    /// stack of the host exposes the name, or another stack or a rejected stack may still use it.
    NotPurged,
}

/// A kind of request the controller refused, and how often: the same host, stack and reason are
/// one entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Refused {
    host: String,
    stack: Option<String>,
    reason: RefusalReason,
    times: Counted,
}

/// How many times a request was refused, and how long ago the last time was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Counted {
    count: u32,
    seconds_ago: u64,
}

impl Counted {
    /// Refused `count` times, the last one `seconds_ago` seconds ago.
    #[must_use]
    pub const fn new(count: u32, seconds_ago: u64) -> Self {
        Self { count, seconds_ago }
    }

    /// How many times.
    #[must_use]
    pub const fn count(self) -> u32 {
        self.count
    }

    /// Seconds since the last time.
    #[must_use]
    pub const fn seconds_ago(self) -> u64 {
        self.seconds_ago
    }
}

impl Refused {
    /// `host`'s requests were refused for `reason`, `times` over.
    #[must_use]
    pub fn new<Host: Into<String>>(host: Host, reason: RefusalReason, times: Counted) -> Self {
        Self {
            host: host.into(),
            stack: None,
            reason,
            times,
        }
    }

    /// The same refusal, of requests that named the stack `stack`.
    #[must_use]
    pub fn for_stack<Name: Into<String>>(self, stack: Name) -> Self {
        Self {
            stack: Some(stack.into()),
            ..self
        }
    }

    /// The host whose agent asked.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The stack the request named, when it named a valid one.
    #[must_use]
    pub fn stack(&self) -> Option<&str> {
        self.stack.as_deref()
    }

    /// Why it was refused.
    #[must_use]
    pub const fn reason(&self) -> RefusalReason {
        self.reason
    }

    /// How often, and when last.
    #[must_use]
    pub const fn times(&self) -> Counted {
        self.times
    }
}

/// What a recorded event says happened. On the wire it is the lower-case word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum EventResult {
    /// The stack was brought up.
    Running,
    /// Compose failed to bring the stack up.
    Failed,
    /// The stack broke a rule and was not deployed.
    Invalid,
    /// The stack left the repository and was taken down, its volumes kept.
    Orphaned,
    /// The stack's tombstone was carried out.
    Purged,
    /// The call to the agent gave no report.
    Unanswered,
}

/// One recorded event: what happened to a stack (or to the call to a host) and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EventStatus {
    host: String,
    #[serde(flatten)]
    subject: EventSubject,
    result: EventResult,
    #[serde(flatten)]
    timing: EventTiming,
}

/// The commit and stack an event is about, when it is about one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
struct EventSubject {
    commit: Option<String>,
    stack: Option<String>,
}

/// When an event happened, and how long its reconcile took.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
struct EventTiming {
    seconds_ago: u64,
    took_ms: Option<u64>,
}

impl EventStatus {
    /// `result` happened on `host`, `seconds_ago` seconds ago.
    #[must_use]
    pub fn new<Host: Into<String>>(host: Host, result: EventResult, seconds_ago: u64) -> Self {
        Self {
            host: host.into(),
            subject: EventSubject {
                commit: None,
                stack: None,
            },
            result,
            timing: EventTiming {
                seconds_ago,
                took_ms: None,
            },
        }
    }

    /// The same event about `stack` at `commit`.
    #[must_use]
    pub fn of_stack<Commit: Into<String>, Stack: Into<String>>(
        self,
        commit: Commit,
        stack: Stack,
    ) -> Self {
        let subject = EventSubject {
            commit: Some(commit.into()),
            stack: Some(stack.into()),
        };
        Self { subject, ..self }
    }

    /// The same event, whose reconcile took `took_ms` milliseconds.
    #[must_use]
    pub fn lasting(self, took_ms: Option<u64>) -> Self {
        let timing = EventTiming {
            took_ms,
            ..self.timing
        };
        Self { timing, ..self }
    }

    /// The host.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The commit the report was for, when there was a report.
    #[must_use]
    pub fn commit(&self) -> Option<&str> {
        self.subject.commit.as_deref()
    }

    /// The stack directory, when the event is about one.
    #[must_use]
    pub fn stack(&self) -> Option<&str> {
        self.subject.stack.as_deref()
    }

    /// What happened.
    #[must_use]
    pub const fn result(&self) -> EventResult {
        self.result
    }

    /// Seconds since it happened.
    #[must_use]
    pub const fn seconds_ago(&self) -> u64 {
        self.timing.seconds_ago
    }

    /// How long the reconcile took, in milliseconds, when the agent said.
    #[must_use]
    pub const fn took_ms(&self) -> Option<u64> {
        self.timing.took_ms
    }
}

/// Why a host or stack runs something other than the target commit says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DriftReason {
    /// The host's last report is for another commit than the target, and it has not caught up.
    Behind,
    /// The stack is `failed` or `invalid` in the host's last report.
    NotRunning,
    /// The agent's probe found containers of the stack that differ from what the commit
    /// declares; `services` says which.
    Diverged,
    /// The device of a node has other tags than git declares, and the device or git has a tag
    /// stack nodes may not carry: the operator must act.
    TagsNotAllowed,
    /// The device of a node has other tags than git declares, and Tailscale refused to set them or
    /// could not be reached: retried every poll.
    TagsNotApplied,
}

/// A host or a stack of it whose last report differs from what git says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Drifted {
    host: String,
    stack: Option<String>,
    reason: DriftReason,
    #[serde(flatten)]
    found: DriftDetails,
}

/// What differs, when the reason has details: shown flat in [`Drifted`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
struct DriftDetails {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    services: Vec<ServiceDrift>,
    /// The hostname of the node, for the tag reasons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    node: Option<String>,
    /// The tags git declares for the node, for the tag reasons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    declared: Option<Vec<String>>,
    /// The tags the node's device carries, for the tag reasons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    actual: Option<Vec<String>>,
}

impl Drifted {
    /// The whole `host` differs, for `reason`.
    #[must_use]
    pub fn new<Host: Into<String>>(host: Host, reason: DriftReason) -> Self {
        Self {
            host: host.into(),
            stack: None,
            reason,
            found: DriftDetails::default(),
        }
    }

    /// The same drift, with the `services` that differ.
    #[must_use]
    pub fn with_services(self, services: Vec<ServiceDrift>) -> Self {
        let found = DriftDetails {
            services,
            ..self.found
        };
        Self { found, ..self }
    }

    /// The same drift, of the node called `node`.
    #[must_use]
    pub fn of_node<Node: Into<String>>(self, node: Node) -> Self {
        let found = DriftDetails {
            node: Some(node.into()),
            ..self.found
        };
        Self { found, ..self }
    }

    /// The same drift, of a node git gives the `declared` tags whose device carries the `actual`
    /// ones.
    #[must_use]
    pub fn with_tags(self, declared: Vec<String>, actual: Vec<String>) -> Self {
        let found = DriftDetails {
            declared: Some(declared),
            actual: Some(actual),
            ..self.found
        };
        Self { found, ..self }
    }

    /// The node's hostname, for the tag reasons.
    #[must_use]
    pub fn node(&self) -> Option<&str> {
        self.found.node.as_deref()
    }

    /// The tags git declares, for the tag reasons.
    #[must_use]
    pub fn declared(&self) -> &[String] {
        self.found.declared.as_deref().unwrap_or_default()
    }

    /// The tags the device carries, for the tag reasons.
    #[must_use]
    pub fn actual(&self) -> &[String] {
        self.found.actual.as_deref().unwrap_or_default()
    }

    /// The services whose containers differ, for a [`DriftReason::Diverged`] stack.
    #[must_use]
    pub fn services(&self) -> &[ServiceDrift] {
        &self.found.services
    }

    /// The same drift, of `stack` alone.
    #[must_use]
    pub fn of_stack<Stack: Into<String>>(self, stack: Stack) -> Self {
        Self {
            stack: Some(stack.into()),
            ..self
        }
    }

    /// The host.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The stack directory, when only one stack drifted.
    #[must_use]
    pub fn stack(&self) -> Option<&str> {
        self.stack.as_deref()
    }

    /// Why.
    #[must_use]
    pub const fn reason(&self) -> &DriftReason {
        &self.reason
    }
}

/// What a node advertises that the tailnet has not approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    /// Subnet routes.
    Routes,
    /// The exit node.
    ExitNode,
}

/// A tailnet node of a stack that advertises routes or an exit node the tailnet has not approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PendingApproval {
    host: String,
    stack: String,
    node: String,
    kind: ApprovalKind,
}

impl PendingApproval {
    /// The `node` of `stack` on `host` waits for its subnet routes to be approved.
    #[must_use]
    pub fn new<Host: Into<String>, Stack: Into<String>, Node: Into<String>>(
        host: Host,
        stack: Stack,
        node: Node,
    ) -> Self {
        Self {
            host: host.into(),
            stack: stack.into(),
            node: node.into(),
            kind: ApprovalKind::Routes,
        }
    }

    /// The same approval, waited for by `kind`.
    #[must_use]
    pub fn of_kind(self, kind: ApprovalKind) -> Self {
        Self { kind, ..self }
    }

    /// The host.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The stack directory name.
    #[must_use]
    pub fn stack(&self) -> &str {
        &self.stack
    }

    /// The node's hostname.
    #[must_use]
    pub fn node(&self) -> &str {
        &self.node
    }

    /// What waits.
    #[must_use]
    pub const fn kind(&self) -> ApprovalKind {
        self.kind
    }
}

/// What is wrong, beside what each host reported: shown flat in [`ControllerStatus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
struct Trouble {
    invalid: Option<InvalidCommit>,
    fetch_error: Option<String>,
    #[serde(default)]
    refusals: Vec<Refused>,
    #[serde(flatten)]
    history: History,
}

/// What the controller derived or recorded about the hosts over time: shown flat in
/// [`ControllerStatus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
struct History {
    #[serde(default)]
    drift: Vec<Drifted>,
    #[serde(default)]
    events: Vec<EventStatus>,
    #[serde(default)]
    pending_approvals: Vec<PendingApproval>,
    #[serde(default)]
    approvals_unread: Option<String>,
}

/// The body of `GET /v1/fleet`.
///
/// Absent values are `null`, never left out. `target` is the last good commit and stays in force
/// while `invalid` names a newer commit whose tree cannot be read, or `fetch_error` says the remote
/// cannot be reached. `refusals` lists the requests for nodes the controller refused (at most 50
/// entries, kept in memory and forgotten when the controller restarts); a status without it
/// (from an older controller) reads as having none.
///
/// `served` lists the web pages the target's stacks serve, one entry per route, and is empty
/// while the controller does not know the tailnet's name; a status without it (from an older
/// controller) reads as having none.
///
/// An operator gets the whole fleet. An agent gets only its own host: the target with the
/// rejected stacks of its host, its own `HostStatus` and its own refusals, and never `invalid` or
/// `fetch_error`, and no `served` route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ControllerStatus {
    target: Option<TargetStatus>,
    #[serde(flatten)]
    trouble: Trouble,
    hosts: Vec<HostStatus>,
    #[serde(default)]
    served: Vec<Served>,
}

impl ControllerStatus {
    /// The status with the given `target` and `hosts`, and nothing wrong.
    #[must_use]
    pub fn new(target: Option<TargetStatus>, hosts: Vec<HostStatus>) -> Self {
        Self {
            target,
            trouble: Trouble::default(),
            hosts,
            served: Vec::new(),
        }
    }

    /// The same status with the web pages the target's stacks have `served`.
    #[must_use]
    pub fn with_served(self, served: Vec<Served>) -> Self {
        Self { served, ..self }
    }

    /// The web pages the target's stacks serve.
    #[must_use]
    pub fn served(&self) -> &[Served] {
        &self.served
    }

    /// The same status with the newest commit `invalid`.
    #[must_use]
    pub fn with_invalid(self, invalid: InvalidCommit) -> Self {
        let trouble = Trouble {
            invalid: Some(invalid),
            ..self.trouble
        };
        Self { trouble, ..self }
    }

    /// The same status where the last fetch failed with `reason`.
    #[must_use]
    pub fn with_fetch_error<Reason: Into<String>>(self, reason: Reason) -> Self {
        let trouble = Trouble {
            fetch_error: Some(reason.into()),
            ..self.trouble
        };
        Self { trouble, ..self }
    }

    /// The same status with the requests the controller `refusals` refused.
    #[must_use]
    pub fn with_refusals(self, refusals: Vec<Refused>) -> Self {
        let trouble = Trouble {
            refusals,
            ..self.trouble
        };
        Self { trouble, ..self }
    }

    /// The same status with the hosts and stacks that `drift` from the target.
    #[must_use]
    pub fn with_drift(self, drift: Vec<Drifted>) -> Self {
        let history = History {
            drift,
            ..self.trouble.history
        };
        let trouble = Trouble {
            history,
            ..self.trouble
        };
        Self { trouble, ..self }
    }

    /// The same status with the recent `events`, newest first within each host.
    #[must_use]
    pub fn with_events(self, events: Vec<EventStatus>) -> Self {
        let history = History {
            events,
            ..self.trouble.history
        };
        let trouble = Trouble {
            history,
            ..self.trouble
        };
        Self { trouble, ..self }
    }

    /// The same status with the nodes that advertise `pending` routes or exit nodes the tailnet
    /// has not approved.
    #[must_use]
    pub fn with_pending_approvals(self, pending: Vec<PendingApproval>) -> Self {
        let history = History {
            pending_approvals: pending,
            ..self.trouble.history
        };
        let trouble = Trouble {
            history,
            ..self.trouble
        };
        Self { trouble, ..self }
    }

    /// The same status where the approvals could not be read, for `reason`.
    #[must_use]
    pub fn with_approvals_unread<Reason: Into<String>>(self, reason: Reason) -> Self {
        let history = History {
            approvals_unread: Some(reason.into()),
            ..self.trouble.history
        };
        let trouble = Trouble {
            history,
            ..self.trouble
        };
        Self { trouble, ..self }
    }

    /// The nodes that advertise routes or an exit node the tailnet has not approved.
    #[must_use]
    pub fn pending_approvals(&self) -> &[PendingApproval] {
        &self.trouble.history.pending_approvals
    }

    /// Why the approvals could not be read, when they could not.
    #[must_use]
    pub fn approvals_unread(&self) -> Option<&str> {
        self.trouble.history.approvals_unread.as_deref()
    }

    /// The commit the hosts should be at, once one has loaded.
    #[must_use]
    pub const fn target(&self) -> Option<&TargetStatus> {
        self.target.as_ref()
    }

    /// The newest commit, when its tree cannot be read.
    #[must_use]
    pub const fn invalid(&self) -> Option<&InvalidCommit> {
        self.trouble.invalid.as_ref()
    }

    /// Why the remote could not be fetched, when the last fetch failed.
    #[must_use]
    pub fn fetch_error(&self) -> Option<&str> {
        self.trouble.fetch_error.as_deref()
    }

    /// The requests for nodes the controller refused.
    #[must_use]
    pub fn refusals(&self) -> &[Refused] {
        &self.trouble.refusals
    }

    /// The hosts and stacks whose last report differs from the target.
    #[must_use]
    pub fn drift(&self) -> &[Drifted] {
        &self.trouble.history.drift
    }

    /// The recent events, newest first within each host.
    #[must_use]
    pub fn events(&self) -> &[EventStatus] {
        &self.trouble.history.events
    }

    /// Every host of the repository and every host with an agent.
    #[must_use]
    pub fn hosts(&self) -> &[HostStatus] {
        &self.hosts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controller_status_has_a_stable_wire_shape() {
        let host = HostStatus::new("jao-server", Agent::Mapped, Confirmation::Pending);
        let status = ControllerStatus::new(None, vec![host]).with_fetch_error("offline");
        let json = serde_json::to_string(&status).unwrap();
        let expected = concat!(
            r#"{"target":null,"invalid":null,"fetch_error":"offline","refusals":[],"drift":[],"events":[],"pending_approvals":[],"approvals_unread":null,"#,
            r#""hosts":[{"host":"jao-server","agent":"mapped","confirmation":"pending","report":null}],"served":[]}"#
        );
        assert_eq!(json, expected);
    }

    #[test]
    fn the_controller_status_round_trips() {
        let target = TargetStatus::new("abcdef0", Vec::new());
        let invalid = InvalidCommit::new("1234567", vec!["hosts: unreadable".to_owned()]);
        let status = ControllerStatus::new(Some(target), Vec::new()).with_invalid(invalid);
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(
            serde_json::from_str::<ControllerStatus>(&json).unwrap(),
            status
        );
    }

    #[test]
    fn a_status_without_refusals_reads_as_having_none() {
        let json = r#"{"target":null,"invalid":null,"fetch_error":null,"hosts":[]}"#;
        let status: ControllerStatus = serde_json::from_str(json).unwrap();
        assert_eq!(status.refusals(), []);
    }

    #[test]
    fn an_event_has_a_stable_wire_shape_and_a_status_without_events_reads_as_having_none() {
        let event = EventStatus::new("jao-server", EventResult::Failed, 5)
            .of_stack("abc1234", "hosts/jao-server/web")
            .lasting(Some(1200));
        let json = serde_json::to_string(&event).unwrap();
        let expected = concat!(
            r#"{"host":"jao-server","commit":"abc1234","stack":"hosts/jao-server/web","#,
            r#""result":"failed","seconds_ago":5,"took_ms":1200}"#
        );
        assert_eq!(json, expected);
        let old = r#"{"target":null,"invalid":null,"fetch_error":null,"hosts":[]}"#;
        let status: ControllerStatus = serde_json::from_str(old).unwrap();
        assert_eq!(
            (status.events(), status.drift()),
            ([].as_slice(), [].as_slice())
        );
    }

    #[test]
    fn a_drift_has_a_stable_wire_shape() {
        let drift =
            Drifted::new("jao-server", DriftReason::NotRunning).of_stack("hosts/jao-server/web");
        let json = serde_json::to_string(&drift).unwrap();
        let expected =
            r#"{"host":"jao-server","stack":"hosts/jao-server/web","reason":"not_running"}"#;
        assert_eq!(json, expected);
    }

    #[test]
    fn a_tag_drift_names_the_node_and_both_tag_lists() {
        let drift = Drifted::new("jao-server", DriftReason::TagsNotAllowed)
            .of_stack("hosts/jao-server/vault")
            .of_node("vaultwarden")
            .with_tags(vec!["tag:web".to_owned()], vec!["tag:admin".to_owned()]);
        let json = serde_json::to_string(&drift).unwrap();
        let expected = concat!(
            r#"{"host":"jao-server","stack":"hosts/jao-server/vault","reason":"tags_not_allowed","#,
            r#""node":"vaultwarden","declared":["tag:web"],"actual":["tag:admin"]}"#
        );
        assert_eq!(json, expected);
        assert_eq!(serde_json::from_str::<Drifted>(&json).unwrap(), drift);
    }

    #[test]
    fn a_refusal_has_a_stable_wire_shape() {
        let times = Counted::new(2, 30);
        let refused =
            Refused::new("jao-server", RefusalReason::RateLimited, times).for_stack("vault");
        let json = serde_json::to_string(&refused).unwrap();
        let expected = concat!(
            r#"{"host":"jao-server","stack":"vault","reason":"rate_limited","#,
            r#""times":{"count":2,"seconds_ago":30}}"#
        );
        assert_eq!(json, expected);
    }
}
