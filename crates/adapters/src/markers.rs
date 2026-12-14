//! The markers that stop the agent from trying a commit again after it rolled the commit back.
//!
//! One file per project in the state directory of the agent, `<state>/<project>.toml`: the commit
//! that was rolled back, which mechanism rolled it back and a closed [`Cause`], never the text of
//! an error. The state directory is not part of the checkout, so a checkout never cleans it. The
//! rollback pins of a project sit beside it as `<state>/<project>.pins.yaml`.
//!
//! Before this scheme the markers were loose files in the `.git` directory of the checkout. They
//! are still honoured when the new file is absent and are deleted when the new file is written.

use std::path::{Path, PathBuf};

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

    /// The loose file in the git directory that older agents used for this kind, relative to the
    /// checkout.
    fn legacy(self, project: &ProjectName) -> PathBuf {
        match self {
            Self::Rollback => PathBuf::from(format!(".git/aegis-rollback-failed-{project}")),
            Self::Handoff => PathBuf::from(".git/aegis-handoff-failed"),
        }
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

/// The wire form of a marker file, which Aegis owns.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    rolled_back: String,
    kind: String,
    reason: String,
}

impl Wire {
    fn describing(marker: &Marker) -> Self {
        Self {
            rolled_back: marker.commit.to_string(),
            kind: marker.kind.key().to_owned(),
            reason: marker.cause.key().to_owned(),
        }
    }

    fn into_marker(self, project: &ProjectName) -> Option<Marker> {
        let commit = CommitSha::new(self.rolled_back).ok()?;
        let kind = Kind::parse(&self.kind)?;
        let marker = Marker::new(project.clone(), commit, kind);
        Some(marker.because(Cause::parse(&self.reason)))
    }
}

/// The markers of one agent: its state directory and the checkout whose `.git` directory held
/// them before.
#[derive(Debug, Clone)]
pub struct Markers {
    state: PathBuf,
    checkout: PathBuf,
}

impl Markers {
    /// The markers kept in `state`, and the loose files of older agents in `checkout`.
    #[must_use]
    pub fn new<State: Into<PathBuf>, Directory: Into<PathBuf>>(
        state: State,
        checkout: Directory,
    ) -> Self {
        Self {
            state: state.into(),
            checkout: checkout.into(),
        }
    }

    /// The markers of an agent whose checkout is `checkout`, kept in the `state` directory beside
    /// it, which is where `aegis install` puts it.
    #[must_use]
    pub fn beside<Directory: Into<PathBuf>>(checkout: Directory) -> Self {
        let checkout = checkout.into();
        let parent = checkout.parent().unwrap_or(&checkout);
        Self::new(parent.join("state"), checkout)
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

    /// The checkout older agents kept their markers in.
    #[must_use]
    pub fn checkout(&self) -> &Path {
        &self.checkout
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

    /// The marker of `project`, or the one an older agent wrote as `legacy` when there is none.
    pub async fn read(&self, project: &ProjectName, legacy: Kind) -> Option<Marker> {
        match tokio::fs::read_to_string(self.path(project)).await {
            Ok(text) => parse(&text, project),
            Err(_) => self.read_legacy(project, legacy).await,
        }
    }

    async fn read_legacy(&self, project: &ProjectName, kind: Kind) -> Option<Marker> {
        let path = self.checkout.join(kind.legacy(project));
        let text = tokio::fs::read_to_string(path).await.ok()?;
        let first = text.lines().next()?;
        let commit = CommitSha::new(first.trim()).ok()?;
        Some(Marker::new(project.clone(), commit, kind))
    }

    /// Remember `marker`, and forget the loose file of an older agent it replaces. A failure to
    /// write is ignored: the worst it costs is one more try of the commit.
    pub async fn write(&self, marker: &Marker) {
        self.store(marker).await.unwrap_or_default();
        self.forget_legacy(marker.project(), marker.kind()).await;
    }

    async fn store(&self, marker: &Marker) -> Option<()> {
        let text = toml::to_string(&Wire::describing(marker)).ok()?;
        tokio::fs::create_dir_all(&self.state).await.ok()?;
        tokio::fs::write(self.path(marker.project()), text)
            .await
            .ok()
    }

    /// Forget the marker of `project`, including the loose file of an older agent for `legacy`.
    pub async fn clear(&self, project: &ProjectName, legacy: Kind) {
        tokio::fs::remove_file(self.path(project)).await.ok();
        self.forget_legacy(project, legacy).await;
    }

    async fn forget_legacy(&self, project: &ProjectName, kind: Kind) {
        let path = self.checkout.join(kind.legacy(project));
        tokio::fs::remove_file(path).await.ok();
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
