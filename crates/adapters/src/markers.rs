//! The markers that stop the agent from trying a commit again after it rolled the commit back.
//!
//! One file per project in the state directory of the agent, `<state>/<project>.toml`: the commit
//! that was rolled back, which mechanism rolled it back and a closed [`Cause`], never the text of
//! an error. The state directory is not part of the checkout, so a checkout never cleans it. The
//! rollback pins of a project sit beside it as `<state>/<project>.pins.yaml`.

use std::path::{Path, PathBuf};

use aegis_api::version_1::{MarkerCause, MarkerKind, MarkerStatus};
use aegis_domain::{CommitSha, ProjectName};
use serde::{Deserialize, Serialize};

/// Which mechanism rolled the commit back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The agent rolled back a stack it deploys itself, such as the controller's.
    Rollback,
    /// The helper rolled back the upgrade of the agent's own stack.
    Handoff,
}

impl Kind {
    const fn key(self) -> &'static str {
        match self {
            Self::Rollback => "rollback",
            Self::Handoff => "handoff",
        }
    }

    fn parse(key: &str) -> Option<Self> {
        [Self::Rollback, Self::Handoff]
            .into_iter()
            .find(|kind| kind.key() == key)
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.key())
    }
}

const RESTORE_FAILED: &str =
    "the new containers were not healthy and the previous images could not be put back";

/// Why the commit was rolled back, as a closed set that holds no text of an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The new containers were not healthy.
    Unhealthy,
    /// `docker compose` could not apply the commit.
    DeployFailed,
    /// The previous images could not be put back either.
    RestoreFailed,
    /// The commit was rolled back and nothing more was recorded, such as by an older agent.
    Unspecified,
}

impl Cause {
    const fn key(self) -> &'static str {
        match self {
            Self::Unhealthy => "unhealthy",
            Self::DeployFailed => "deploy_failed",
            Self::RestoreFailed => "restore_failed",
            Self::Unspecified => "unspecified",
        }
    }

    fn parse(key: &str) -> Self {
        [Self::Unhealthy, Self::DeployFailed, Self::RestoreFailed]
            .into_iter()
            .find(|cause| cause.key() == key)
            .unwrap_or(Self::Unspecified)
    }

    /// What an operator reads.
    #[must_use]
    pub const fn sentence(self) -> &'static str {
        match self {
            Self::Unhealthy => "the new containers were not healthy",
            Self::DeployFailed => "docker compose could not apply it",
            Self::RestoreFailed => RESTORE_FAILED,
            Self::Unspecified => "no reason was recorded",
        }
    }
}

impl std::fmt::Display for Cause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.sentence())
    }
}

/// A commit the agent rolled back for a project, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    project: ProjectName,
    commit: CommitSha,
    kind: Kind,
    cause: Cause,
}

impl Marker {
    /// A marker that `kind` wrote for `commit` of `project`, with no cause recorded.
    #[must_use]
    pub const fn new(project: ProjectName, commit: CommitSha, kind: Kind) -> Self {
        Self {
            project,
            commit,
            kind,
            cause: Cause::Unspecified,
        }
    }

    /// The same marker, rolled back because of `cause`.
    #[must_use]
    pub const fn because(mut self, cause: Cause) -> Self {
        self.cause = cause;
        self
    }

    /// The project the commit was rolled back for.
    #[must_use]
    pub const fn project(&self) -> &ProjectName {
        &self.project
    }

    /// The commit that was rolled back.
    #[must_use]
    pub const fn commit(&self) -> &CommitSha {
        &self.commit
    }

    /// Which mechanism rolled it back.
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.kind
    }

    /// Why it was rolled back.
    #[must_use]
    pub const fn cause(&self) -> Cause {
        self.cause
    }
}

impl From<Kind> for MarkerKind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Rollback => Self::Rollback,
            Kind::Handoff => Self::Handoff,
        }
    }
}

impl From<MarkerKind> for Kind {
    fn from(kind: MarkerKind) -> Self {
        match kind {
            MarkerKind::Rollback => Self::Rollback,
            MarkerKind::Handoff => Self::Handoff,
        }
    }
}

impl From<Cause> for MarkerCause {
    fn from(cause: Cause) -> Self {
        match cause {
            Cause::Unhealthy => Self::Unhealthy,
            Cause::DeployFailed => Self::DeployFailed,
            Cause::RestoreFailed => Self::RestoreFailed,
            Cause::Unspecified => Self::Unspecified,
        }
    }
}

impl From<MarkerCause> for Cause {
    fn from(cause: MarkerCause) -> Self {
        match cause {
            MarkerCause::Unhealthy => Self::Unhealthy,
            MarkerCause::DeployFailed => Self::DeployFailed,
            MarkerCause::RestoreFailed => Self::RestoreFailed,
            MarkerCause::Unspecified => Self::Unspecified,
        }
    }
}

impl From<&Marker> for MarkerStatus {
    fn from(marker: &Marker) -> Self {
        let status = Self::new(
            marker.project.as_str(),
            marker.commit.as_str(),
            marker.kind.into(),
        );
        status.because(marker.cause.into())
    }
}

impl Marker {
    /// The marker a wire `status` describes, or `None` when its project or commit is not valid.
    #[must_use]
    pub fn from_status(status: &MarkerStatus) -> Option<Self> {
        let project = ProjectName::parse(status.project())?;
        let commit = CommitSha::new(status.commit()).ok()?;
        let marker = Self::new(project, commit, status.kind().into());
        Some(marker.because(status.cause().into()))
    }
}

/// The wire form of a marker file, which Aegis owns. A file holds the marker keys, the commit the
/// project was applied at, or both.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rolled_back: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    applied: Option<String>,
}

impl Wire {
    fn describing(marker: &Marker) -> Self {
        Self {
            rolled_back: Some(marker.commit.to_string()),
            kind: Some(marker.kind.key().to_owned()),
            reason: Some(marker.cause.key().to_owned()),
            applied: None,
        }
    }

    const fn is_empty(&self) -> bool {
        self.rolled_back.is_none() && self.applied.is_none()
    }

    /// The same record without its marker keys.
    fn without_marker(self) -> Self {
        Self {
            applied: self.applied,
            ..Self::default()
        }
    }

    /// The same record whose marker keys are those of `marker`.
    fn with_marker(self, marker: &Marker) -> Self {
        Self {
            applied: self.applied,
            ..Self::describing(marker)
        }
    }

    /// The same record applied at `commit`.
    fn applied_at(self, commit: &CommitSha) -> Self {
        Self {
            applied: Some(commit.to_string()),
            ..self
        }
    }

    fn into_marker(self, project: &ProjectName) -> Option<Marker> {
        let commit = CommitSha::new(self.rolled_back?).ok()?;
        let kind = Kind::parse(&self.kind?)?;
        let marker = Marker::new(project.clone(), commit, kind);
        Some(marker.because(Cause::parse(&self.reason.unwrap_or_default())))
    }
}

/// The markers of one agent, kept in its state directory.
#[derive(Debug, Clone)]
pub struct Markers {
    state: PathBuf,
}

impl Markers {
    /// The markers kept in `state`.
    #[must_use]
    pub fn new<State: Into<PathBuf>>(state: State) -> Self {
        Self {
            state: state.into(),
        }
    }

    /// The markers of an agent whose checkout is `checkout`, kept in the `state` directory beside
    /// it, which is where `aegis install` puts it.
    #[must_use]
    pub fn beside<Directory: Into<PathBuf>>(checkout: Directory) -> Self {
        let checkout = checkout.into();
        let parent = checkout.parent().unwrap_or(&checkout);
        Self::new(parent.join("state"))
    }

    /// The same markers kept in `state`.
    #[must_use]
    pub fn with_state<State: Into<PathBuf>>(mut self, state: State) -> Self {
        self.state = state.into();
        self
    }

    /// The directory the markers are kept in.
    #[must_use]
    pub fn state(&self) -> &Path {
        &self.state
    }

    /// The file that holds the marker of `project`.
    #[must_use]
    pub fn path(&self, project: &ProjectName) -> PathBuf {
        self.state.join(format!("{project}.toml"))
    }

    /// The file the rollback of `project` writes its previous images to.
    #[must_use]
    pub fn pins_path(&self, project: &ProjectName) -> PathBuf {
        self.state.join(format!("{project}.pins.yaml"))
    }

    /// The marker of `project`, or `None` when it has none.
    pub async fn read(&self, project: &ProjectName) -> Option<Marker> {
        self.record(project).await.into_marker(project)
    }

    /// The record of `project`: empty when the file is absent or unreadable, a lost record.
    async fn record(&self, project: &ProjectName) -> Wire {
        let text = tokio::fs::read_to_string(self.path(project)).await;
        text.ok()
            .and_then(|text| toml::from_str::<Wire>(&text).ok())
            .unwrap_or_default()
    }

    /// The commit `project` was last applied at, or `None` when no record says so.
    pub async fn applied(&self, project: &ProjectName) -> Option<CommitSha> {
        let text = self.record(project).await.applied?;
        CommitSha::new(text).ok()
    }

    /// Remember that `project` was applied at `commit`, keeping its marker. A failure to write is
    /// ignored: the record is then unknown, which never makes the agent apply a stack again.
    pub async fn record_applied(&self, project: &ProjectName, commit: &CommitSha) {
        let record = self.record(project).await.applied_at(commit);
        self.store(project, &record).await.unwrap_or_default();
    }

    /// Remember `marker`. A failure to write is ignored: the worst it costs is one more try of the commit.
    pub async fn write(&self, marker: &Marker) {
        let record = self.record(marker.project()).await.with_marker(marker);
        self.store(marker.project(), &record)
            .await
            .unwrap_or_default();
    }

    async fn store(&self, project: &ProjectName, record: &Wire) -> Option<()> {
        persist(&self.state, self.path(project), record).await
    }

    /// Forget the marker of `project`. The commit the project was applied at stays.
    pub async fn clear(&self, project: &ProjectName) {
        let record = self.record(project).await.without_marker();
        self.store(project, &record).await.unwrap_or_default();
    }

    /// Every marker in the state directory, by project name.
    pub async fn list(&self) -> Vec<Marker> {
        let mut found = match tokio::fs::read_dir(&self.state).await {
            Ok(entries) => scan(entries).await,
            Err(_) => Vec::new(),
        };
        found.sort_by_key(|marker| marker.project.to_string());
        found
    }
}

/// Write `record` to `path`, or delete the file when the record is empty.
async fn persist(state: &Path, path: PathBuf, record: &Wire) -> Option<()> {
    if record.is_empty() {
        return tokio::fs::remove_file(path).await.ok();
    }
    let text = toml::to_string(record).ok()?;
    tokio::fs::create_dir_all(state).await.ok()?;
    tokio::fs::write(path, text).await.ok()
}

fn parse(text: &str, project: &ProjectName) -> Option<Marker> {
    let wire = toml::from_str::<Wire>(text).ok()?;
    wire.into_marker(project)
}

async fn load(entry: &tokio::fs::DirEntry) -> Option<Marker> {
    let name = entry.file_name().to_string_lossy().into_owned();
    let project = ProjectName::parse(name.strip_suffix(".toml")?)?;
    let text = tokio::fs::read_to_string(entry.path()).await.ok()?;
    parse(&text, &project)
}

async fn scan(mut entries: tokio::fs::ReadDir) -> Vec<Marker> {
    let mut found = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        found.extend(load(&entry).await);
    }
    found
}
