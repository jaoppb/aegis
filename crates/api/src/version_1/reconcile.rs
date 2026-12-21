//! The reconcile request the controller sends an agent, and the status report that comes back.

use serde::{Deserialize, Serialize};
use utoipa::openapi::schema::{ArrayBuilder, ObjectBuilder, OneOfBuilder, Schema, Type};
use utoipa::openapi::{Ref, RefOr};
use utoipa::{PartialSchema, ToSchema};

/// The path of the reconcile endpoint, served by agents.
pub const RECONCILIATIONS_PATH: &str = "/v1/reconciliations";

/// The path of the status of one host, served by the controller.
///
/// The agent of `{host}` `PUT`s its [`StatusReport`] there. Statuses: `204` the report was
/// recorded, `400` the commit or the host of the body is malformed or is not the host of the path,
/// `403` the caller is no agent of the host in the path.
pub const HOST_STATUS_PATH: &str = "/v1/hosts/{host}/status";

/// The path of the status of `host`, a directory name under `hosts/`.
#[must_use]
pub fn host_status_path(host: &str) -> String {
    format!("/v1/hosts/{host}/status")
}

/// The most bytes the controller takes from an agent in one message: 1 MiB.
///
/// It applies to the answer of `POST /v1/reconciliations` and to the body of an agent's
/// `PUT /v1/hosts/{host}/status`. A larger answer is abandoned without being kept, and shows in
/// the status of the host as a failure.
pub const MAX_REPLY_BYTES: usize = 1_048_576;

/// The body of `POST /v1/reconciliations`: converge the host to one commit of the repository. The
/// commit is 7 to 64 lower-case hex digits; anything else is answered `400`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReconcileRequest {
    commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stack: Option<String>,
}

impl ReconcileRequest {
    /// A request for `commit`, written as hex digits.
    #[must_use]
    pub fn new<Text: Into<String>>(commit: Text) -> Self {
        Self {
            commit: commit.into(),
            stack: None,
        }
    }

    /// The same request, limited to the stack named `stack`: the agent leaves the others alone
    /// and does not report to the controller, because a partial report must not stand for the
    /// host.
    #[must_use]
    pub fn only<Text: Into<String>>(self, stack: Text) -> Self {
        Self {
            stack: Some(stack.into()),
            ..self
        }
    }

    /// The commit to converge to.
    #[must_use]
    pub fn commit(&self) -> &str {
        &self.commit
    }

    /// The only stack to converge, when not all of them.
    #[must_use]
    pub fn stack(&self) -> Option<&str> {
        self.stack.as_deref()
    }
}

/// What happened to a stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum StackState {
    /// The stack was brought up.
    Running,
    /// Compose failed to bring the stack up.
    Failed,
    /// The stack broke a rule and was not deployed.
    Invalid,
    /// The stack left the repository: it was taken down and its volumes are kept. The details
    /// list what was kept; `directory` is where the stack used to live.
    Orphaned,
    /// The stack's tombstone was carried out and its directory can be deleted from the repository.
    Purged,
}

/// Whether the backups of a stack are as recent as they should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Punctuality {
    /// Every volume with an archive has one younger than two intervals.
    OnTime,
    /// A volume's newest archive is older than two intervals.
    Overdue,
}

/// How the scheduled backups of a stack stand, as its agent reports them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct BackupStatus {
    last_success: Option<u64>,
    failure: Option<String>,
    punctuality: Punctuality,
}

impl BackupStatus {
    /// Every volume was backed up at `last_success` (seconds since the Unix epoch) at the oldest,
    /// the last attempt failed for `failure` when it did, and the backups are late as
    /// `punctuality` says. The failure never holds backup contents.
    #[must_use]
    pub const fn new(
        last_success: Option<u64>,
        failure: Option<String>,
        punctuality: Punctuality,
    ) -> Self {
        Self {
            last_success,
            failure,
            punctuality,
        }
    }

    /// When the oldest of the volumes' newest archives was taken, in seconds since the Unix
    /// epoch; `None` while a volume has no archive.
    #[must_use]
    pub const fn last_success(&self) -> Option<u64> {
        self.last_success
    }

    /// Why the last attempt failed, when it did.
    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Whether the backups are as recent as they should be.
    #[must_use]
    pub const fn punctuality(&self) -> Punctuality {
        self.punctuality
    }
}

/// How the live containers of a service differ from what the commit declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServiceDriftKind {
    /// The compose file declares the service and no container of it exists.
    Missing,
    /// A container of the service exists and does not run.
    Stopped,
    /// A container of the project belongs to no service the compose file declares.
    Extra,
    /// The container runs another image, or another configuration, than the last deploy made.
    Changed,
}

/// A service whose live containers differ from what the commit declares, found by the agent's
/// probe of Docker between reconciles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ServiceDrift {
    service: String,
    kind: ServiceDriftKind,
}

impl ServiceDrift {
    /// The `service` differs, as `kind` says. It is a service name, never Docker output.
    #[must_use]
    pub fn new<Service: Into<String>>(service: Service, kind: ServiceDriftKind) -> Self {
        Self {
            service: service.into(),
            kind,
        }
    }

    /// The service.
    #[must_use]
    pub fn service(&self) -> &str {
        &self.service
    }

    /// How it differs.
    #[must_use]
    pub const fn kind(&self) -> ServiceDriftKind {
        self.kind
    }
}

/// The result for one stack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackStatus {
    directory: String,
    state: StackState,
    details: Vec<String>,
    #[serde(flatten)]
    standing: Standing,
}

/// What an agent knows of a stack between reconciles: how its backups stand and which of its
/// services differ from the commit. Both are left out of the JSON when there is nothing to say,
/// and they sit beside the other fields of [`StackStatus`] on the wire.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Standing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backup: Option<BackupStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    drift: Vec<ServiceDrift>,
}

/// The schema is written by hand because the fields of `Standing` are flat in the JSON, which the
/// derive cannot say without an `allOf` that changes what clients generate.
impl PartialSchema for StackStatus {
    fn schema() -> RefOr<Schema> {
        let text = || ObjectBuilder::new().schema_type(Type::String);
        let strings = ArrayBuilder::new().items(text());
        let drift = ArrayBuilder::new().items(Ref::from_schema_name("ServiceDrift"));
        let object = ObjectBuilder::new()
            .description(Some("The result for one stack."))
            .property("directory", text())
            .property("state", Ref::from_schema_name("StackState"))
            .property("details", strings)
            .property("backup", nullable("BackupStatus"))
            .property("drift", drift)
            .required("directory")
            .required("state")
            .required("details");
        object.into()
    }
}

/// A reference to the schema `name`, or null.
fn nullable(name: &str) -> OneOfBuilder {
    let null = ObjectBuilder::new().schema_type(Type::Null);
    OneOfBuilder::new()
        .item(Ref::from_schema_name(name))
        .item(null)
}

impl ToSchema for StackStatus {
    fn schemas(schemas: &mut Vec<(String, RefOr<Schema>)>) {
        schemas.push((BackupStatus::name().into(), BackupStatus::schema()));
        BackupStatus::schemas(schemas);
        schemas.push((StackState::name().into(), StackState::schema()));
        schemas.push((ServiceDrift::name().into(), ServiceDrift::schema()));
        ServiceDrift::schemas(schemas);
    }
}

impl StackStatus {
    /// The `state` of the stack in `directory`, with `details` such as the violations or the
    /// failure.
    #[must_use]
    pub fn new<Text: Into<String>>(
        directory: Text,
        state: StackState,
        details: Vec<String>,
    ) -> Self {
        Self {
            directory: directory.into(),
            state,
            details,
            standing: Standing::default(),
        }
    }

    /// The same status whose live containers differ from the commit as `drift` says.
    #[must_use]
    pub fn with_drift(self, drift: Vec<ServiceDrift>) -> Self {
        let standing = Standing {
            drift,
            ..self.standing
        };
        Self { standing, ..self }
    }

    /// The services the agent's last probe found different from what the commit declares; empty
    /// when none, and for an older agent.
    #[must_use]
    pub fn drift(&self) -> &[ServiceDrift] {
        &self.standing.drift
    }

    /// The same status with how the stack's scheduled `backup` stands.
    #[must_use]
    pub fn with_backup(self, backup: BackupStatus) -> Self {
        let standing = Standing {
            backup: Some(backup),
            ..self.standing
        };
        Self { standing, ..self }
    }

    /// How the scheduled backups of the stack stand, when it declares any.
    #[must_use]
    pub const fn backup(&self) -> Option<&BackupStatus> {
        self.standing.backup.as_ref()
    }

    /// The stack directory, such as `hosts/jao-server/pihole`.
    #[must_use]
    pub fn directory(&self) -> &str {
        &self.directory
    }

    /// What happened to the stack.
    #[must_use]
    pub const fn state(&self) -> StackState {
        self.state
    }

    /// The violations or the failure message; empty for a running stack.
    #[must_use]
    pub fn details(&self) -> &[String] {
        &self.details
    }
}

/// The body of `PUT /v1/hosts/{host}/status` and of the reconcile answer: what one host did with
/// one commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StatusReport {
    host: String,
    commit: String,
    stacks: Vec<StackStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    took_ms: Option<u64>,
}

impl StatusReport {
    /// The report of `host` for `commit` with one status per stack.
    #[must_use]
    pub fn new<Host: Into<String>, Commit: Into<String>>(
        host: Host,
        commit: Commit,
        stacks: Vec<StackStatus>,
    ) -> Self {
        Self {
            host: host.into(),
            commit: commit.into(),
            stacks,
            took_ms: None,
        }
    }

    /// The same report with `stacks` in place of its own.
    #[must_use]
    pub fn with_stacks(self, stacks: Vec<StackStatus>) -> Self {
        Self { stacks, ..self }
    }

    /// The same report, made by a reconcile that took `took_ms` milliseconds.
    #[must_use]
    pub fn lasting(self, took_ms: u64) -> Self {
        Self {
            took_ms: Some(took_ms),
            ..self
        }
    }

    /// How long the reconcile took, in milliseconds, when the agent measured it.
    #[must_use]
    pub const fn took_ms(&self) -> Option<u64> {
        self.took_ms
    }

    /// The host that reconciled.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The commit it reconciled.
    #[must_use]
    pub fn commit(&self) -> &str {
        &self.commit
    }

    /// One status per stack.
    #[must_use]
    pub fn stacks(&self) -> &[StackStatus] {
        &self.stacks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_and_a_reconcile_request_ignore_fields_they_do_not_know() {
        let report = r#"{"host":"h","commit":"3fe0623","stacks":[],"extra":1}"#;
        let read: StatusReport = serde_json::from_str(report).unwrap();
        assert_eq!(read, StatusReport::new("h", "3fe0623", Vec::new()));
        let request = r#"{"commit":"3fe0623","extra":1}"#;
        assert!(serde_json::from_str::<ReconcileRequest>(request).is_ok());
    }

    #[test]
    fn the_status_of_a_host_lives_under_that_host() {
        assert_eq!(
            host_status_path("jao-server"),
            "/v1/hosts/jao-server/status"
        );
    }

    #[test]
    fn a_reconcile_request_has_a_stable_wire_shape() {
        let json = serde_json::to_string(&ReconcileRequest::new("abc1234")).unwrap();
        assert_eq!(json, r#"{"commit":"abc1234"}"#);
    }

    #[test]
    fn a_request_for_one_stack_names_it_and_an_old_body_still_reads() {
        let json = serde_json::to_string(&ReconcileRequest::new("abc1234").only("web")).unwrap();
        assert_eq!(json, r#"{"commit":"abc1234","stack":"web"}"#);
        let old: ReconcileRequest = serde_json::from_str(r#"{"commit":"abc1234"}"#).unwrap();
        assert_eq!(old.stack(), None);
    }

    #[test]
    fn the_removal_states_have_a_stable_wire_shape() {
        let orphaned = serde_json::to_string(&StackState::Orphaned).unwrap();
        let purged = serde_json::to_string(&StackState::Purged).unwrap();
        assert_eq!(
            (orphaned.as_str(), purged.as_str()),
            (r#""orphaned""#, r#""purged""#)
        );
    }

    #[test]
    fn a_stack_without_backups_keeps_the_wire_shape_it_had_and_an_old_body_still_reads() {
        let stack = StackStatus::new("hosts/h/web", StackState::Running, Vec::new());
        let json = serde_json::to_string(&stack).unwrap();
        assert_eq!(
            json,
            r#"{"directory":"hosts/h/web","state":"running","details":[]}"#
        );
        let read: StackStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(read.backup(), None);
    }

    #[test]
    fn the_backup_status_of_a_stack_has_a_stable_wire_shape() {
        let backup = BackupStatus::new(
            Some(1700),
            Some("disk full".to_owned()),
            Punctuality::Overdue,
        );
        let stack = StackStatus::new("hosts/h/web", StackState::Running, Vec::new());
        let json = serde_json::to_string(&stack.with_backup(backup.clone())).unwrap();
        let expected = r#"{"directory":"hosts/h/web","state":"running","details":[],"backup":{"last_success":1700,"failure":"disk full","punctuality":"overdue"}}"#;
        assert_eq!(json, expected);
        let read: StackStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(read.backup(), Some(&backup));
    }

    #[test]
    fn a_status_report_has_a_stable_wire_shape() {
        let stack = StackStatus::new("hosts/h/web", StackState::Failed, vec!["boom".to_owned()]);
        let report = StatusReport::new("h", "abc1234", vec![stack]);
        let json = serde_json::to_string(&report).unwrap();
        let expected = r#"{"host":"h","commit":"abc1234","stacks":[{"directory":"hosts/h/web","state":"failed","details":["boom"]}]}"#;
        assert_eq!(json, expected);
        assert_eq!(serde_json::from_str::<StatusReport>(&json).unwrap(), report);
    }
}
