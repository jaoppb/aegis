//! The markers of an agent: the commits it rolled back and will not try again.
//!
//! The agent serves them at `/v1/markers` for the controller, and the controller relays them to
//! an operator at `/v1/hosts/{host}/markers`. A marker holds identifiers and closed kinds, never
//! the text of an error.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The route of the markers of an agent, served to the controller.
///
/// `GET` answers a [`MarkerListing`]. Statuses: `200`, `403` the caller is not the controller's
/// tag, `503` the whois lookup failed.
pub const MARKERS_PATH: &str = "/v1/markers";

/// The route of the marker of one project of an agent, served to the controller.
///
/// `DELETE` forgets the marker, so the agent tries its commit again at the next reconcile.
/// Statuses: `204` cleared, `400` the project is not an Aegis project name, `404` the project has
/// no marker (`no_such_marker`), `403` and `503` as [`MARKERS_PATH`].
pub const MARKER_PATH: &str = "/v1/markers/{project}";

/// The route of the markers of a host, served by the controller to an operator and relayed to the
/// agent of the host.
///
/// `GET` answers a [`MarkerListing`]. Statuses: `200`, `403` the caller is not an operator, `404`
/// the controller has no agent for the host, `502` the agent could not be reached, `503` the
/// whois lookup failed.
pub const HOST_MARKERS_PATH: &str = "/v1/hosts/{host}/markers";

/// The route of the marker of one project of a host, relayed to its agent.
///
/// `DELETE` answers `204` once the marker is cleared, `404` when the controller has no agent for
/// the host or the project has no marker (`no_such_marker`), `400` for a malformed name, and
/// `403`, `502` and `503` as [`HOST_MARKERS_PATH`].
pub const HOST_MARKER_PATH: &str = "/v1/hosts/{host}/markers/{project}";

/// The path of the markers of `host`.
#[must_use]
pub fn host_markers_path(host: &str) -> String {
    format!("/v1/hosts/{host}/markers")
}

/// The path of the marker of `project` on `host`.
#[must_use]
pub fn host_marker_path(host: &str, project: &str) -> String {
    format!("/v1/hosts/{host}/markers/{project}")
}

/// The path of the marker of `project` on an agent.
#[must_use]
pub fn marker_path(project: &str) -> String {
    format!("/v1/markers/{project}")
}

/// Which mechanism rolled the commit back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarkerKind {
    /// The agent rolled back a stack it deploys itself, such as the controller's.
    Rollback,
    /// The helper rolled back the upgrade of the agent's own stack.
    Handoff,
}

/// Why the commit was rolled back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarkerCause {
    /// The new containers were not healthy.
    Unhealthy,
    /// `docker compose` could not apply the commit.
    DeployFailed,
    /// The previous images could not be put back either.
    RestoreFailed,
    /// Nothing more was recorded, such as by an older agent.
    Unspecified,
}

/// A commit an agent rolled back for a project, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MarkerStatus {
    project: String,
    commit: String,
    kind: MarkerKind,
    cause: MarkerCause,
}

impl MarkerStatus {
    /// The marker of `project`: `commit` was rolled back by `kind`, for no recorded cause.
    #[must_use]
    pub fn new<Project: Into<String>, Commit: Into<String>>(
        project: Project,
        commit: Commit,
        kind: MarkerKind,
    ) -> Self {
        Self {
            project: project.into(),
            commit: commit.into(),
            kind,
            cause: MarkerCause::Unspecified,
        }
    }

    /// The same marker, rolled back because of `cause`.
    #[must_use]
    pub const fn because(mut self, cause: MarkerCause) -> Self {
        self.cause = cause;
        self
    }

    /// The project the commit was rolled back for, such as `aegis-web`.
    #[must_use]
    pub fn project(&self) -> &str {
        &self.project
    }

    /// The commit that was rolled back.
    #[must_use]
    pub fn commit(&self) -> &str {
        &self.commit
    }

    /// Which mechanism rolled it back.
    #[must_use]
    pub const fn kind(&self) -> MarkerKind {
        self.kind
    }

    /// Why it was rolled back.
    #[must_use]
    pub const fn cause(&self) -> MarkerCause {
        self.cause
    }
}

/// The markers of one host, by project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MarkerListing {
    markers: Vec<MarkerStatus>,
}

impl MarkerListing {
    /// A listing of `markers`.
    #[must_use]
    pub const fn new(markers: Vec<MarkerStatus>) -> Self {
        Self { markers }
    }

    /// The markers, by project.
    #[must_use]
    pub fn markers(&self) -> &[MarkerStatus] {
        &self.markers
    }
}
