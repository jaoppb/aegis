//! The answer of `GET /v1/hosts/{host}/stacks/{stack}/diff`, served by the controller to an
//! operator: what the target commit declares for one stack against what its host last reported,
//! with the override Aegis renders.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::reconcile::StackState;

/// The path of the diff of one stack of one host: `GET` answers a [`StackDiff`].
///
/// Statuses: `200` for a stack the target declares or the host reported, `404` for a host or a
/// stack the controller does not know (`no_such_host`, `no_such_stack`) and `409` when no commit
/// has loaded yet (`not_ready`).
pub const STACK_DIFF_PATH: &str = "/v1/hosts/{host}/stacks/{stack}/diff";

/// The path of the diff of `stack` of `host`, directory names under `hosts/`.
#[must_use]
pub fn stack_diff_path(host: &str, stack: &str) -> String {
    format!("/v1/hosts/{host}/stacks/{stack}/diff")
}

/// The text that stands for a value of an `environment` or `build.args` entry that was removed
/// from a compose text.
pub const REDACTED: &str = "<redacted>";

/// How a stack's report differs from what the target says it should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DifferenceKind {
    /// The host reports what the target declares.
    Same,
    /// The target declares an active stack and the host reported none.
    NotDeployed,
    /// The target purges the stack and the host has not reported it purged.
    PurgePending,
    /// The host reports another state than the target's: see `reported`.
    Unexpected,
    /// The stack is on the host and the target does not declare it.
    Undeclared,
    /// The target rejected the stack: the details list why.
    Rejected,
    /// The host has not reported yet, so there is nothing to compare.
    NoReport,
}

/// The state of the comparison of one stack, with what the agent said about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Difference {
    kind: DifferenceKind,
    reported: Option<StackState>,
    details: Vec<String>,
}

impl Difference {
    /// A difference of `kind`, with the state the host `reported` for the stack, if any.
    #[must_use]
    pub const fn new(kind: DifferenceKind, reported: Option<StackState>) -> Self {
        Self {
            kind,
            reported,
            details: Vec::new(),
        }
    }

    /// The same difference with the `details` the agent or the loader gave.
    #[must_use]
    pub fn with_details(self, details: Vec<String>) -> Self {
        Self { details, ..self }
    }

    /// How the report differs.
    #[must_use]
    pub const fn kind(&self) -> DifferenceKind {
        self.kind
    }

    /// The state the host reported for the stack.
    #[must_use]
    pub const fn reported(&self) -> Option<StackState> {
        self.reported
    }

    /// The lines of detail.
    #[must_use]
    pub fn details(&self) -> &[String] {
        &self.details
    }
}

/// The commit the controller wants and the commit the host last reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiffCommits {
    target: String,
    reported: Option<String>,
}

impl DiffCommits {
    /// The `target` commit and the commit the host `reported`, when it has.
    #[must_use]
    pub fn new<Commit: Into<String>>(target: Commit, reported: Option<String>) -> Self {
        Self {
            target: target.into(),
            reported,
        }
    }

    /// The commit every host should be at.
    #[must_use]
    pub fn target(&self) -> &str {
        &self.target
    }

    /// The commit the host last reported.
    #[must_use]
    pub fn reported(&self) -> Option<&str> {
        self.reported.as_deref()
    }
}

/// A compose text, with every `environment` and `build.args` value replaced by [`REDACTED`], or
/// why there is none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ComposeText {
    text: Option<String>,
    missing: Option<String>,
}

impl ComposeText {
    /// The redacted `text`.
    #[must_use]
    pub fn shown<Text: Into<String>>(text: Text) -> Self {
        Self {
            text: Some(text.into()),
            missing: None,
        }
    }

    /// There is no text, for the `reason`.
    #[must_use]
    pub fn missing<Reason: Into<String>>(reason: Reason) -> Self {
        Self {
            text: None,
            missing: Some(reason.into()),
        }
    }

    /// The text, when there is one.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// Why there is no text.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        self.missing.as_deref()
    }
}

/// The compose file of the target commit and the one of the commit the host last reported, which
/// is what git says the host applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiffComposes {
    desired: ComposeText,
    running: ComposeText,
}

impl DiffComposes {
    /// The `desired` and `running` texts.
    #[must_use]
    pub const fn new(desired: ComposeText, running: ComposeText) -> Self {
        Self { desired, running }
    }

    /// The compose file of the target commit.
    #[must_use]
    pub const fn desired(&self) -> &ComposeText {
        &self.desired
    }

    /// The compose file of the commit the host reported.
    #[must_use]
    pub const fn running(&self) -> &ComposeText {
        &self.running
    }
}

/// The override of one tailnet node of the stack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NodeOverride {
    node: String,
    compose: String,
    caddyfile: Option<String>,
}

impl NodeOverride {
    /// The `compose` override of `node`, with its `caddyfile` when it serves routes.
    #[must_use]
    pub fn new<Node: Into<String>, Compose: Into<String>>(
        node: Node,
        compose: Compose,
        caddyfile: Option<String>,
    ) -> Self {
        Self {
            node: node.into(),
            compose: compose.into(),
            caddyfile,
        }
    }

    /// The node's hostname.
    #[must_use]
    pub fn node(&self) -> &str {
        &self.node
    }

    /// The compose override, whose auth key is the `${AEGIS_TS_AUTHKEY_<NODE>}` placeholder.
    #[must_use]
    pub fn compose(&self) -> &str {
        &self.compose
    }

    /// The Caddyfile of the node.
    #[must_use]
    pub fn caddyfile(&self) -> Option<&str> {
        self.caddyfile.as_deref()
    }
}

/// Where the tailnet name of a rendering comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TailnetSource {
    /// The controller read the name from Tailscale.
    Tailscale,
    /// The controller could not learn the name, so a placeholder stands in.
    Placeholder,
}

/// The overrides of a stack and the tailnet name they were rendered with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiffOverrides {
    tailnet: String,
    source: TailnetSource,
    nodes: Vec<NodeOverride>,
}

impl DiffOverrides {
    /// The override of each of `nodes`, rendered with `tailnet`, which `source` says where it
    /// comes from.
    #[must_use]
    pub fn new<Tailnet: Into<String>>(
        tailnet: Tailnet,
        source: TailnetSource,
        nodes: Vec<NodeOverride>,
    ) -> Self {
        Self {
            tailnet: tailnet.into(),
            source,
            nodes,
        }
    }

    /// The tailnet name of the rendering.
    #[must_use]
    pub fn tailnet(&self) -> &str {
        &self.tailnet
    }

    /// Where the tailnet name comes from.
    #[must_use]
    pub const fn source(&self) -> TailnetSource {
        self.source
    }

    /// The override of each node.
    #[must_use]
    pub fn nodes(&self) -> &[NodeOverride] {
        &self.nodes
    }
}

/// The compose texts of a stack and the overrides Aegis renders for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiffContents {
    composes: DiffComposes,
    overrides: DiffOverrides,
}

impl DiffContents {
    /// The `composes` and the `overrides`.
    #[must_use]
    pub const fn new(composes: DiffComposes, overrides: DiffOverrides) -> Self {
        Self {
            composes,
            overrides,
        }
    }

    /// The compose texts.
    #[must_use]
    pub const fn composes(&self) -> &DiffComposes {
        &self.composes
    }

    /// The rendered overrides.
    #[must_use]
    pub const fn overrides(&self) -> &DiffOverrides {
        &self.overrides
    }
}

/// One stack of one host: the target against the last report, and what to read beside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StackDiff {
    commits: DiffCommits,
    difference: Difference,
    contents: DiffContents,
}

impl StackDiff {
    /// The diff made of its three parts.
    #[must_use]
    pub const fn new(commits: DiffCommits, difference: Difference, contents: DiffContents) -> Self {
        Self {
            commits,
            difference,
            contents,
        }
    }

    /// The target and the reported commit.
    #[must_use]
    pub const fn commits(&self) -> &DiffCommits {
        &self.commits
    }

    /// How the report differs.
    #[must_use]
    pub const fn difference(&self) -> &Difference {
        &self.difference
    }

    /// The compose texts and the overrides.
    #[must_use]
    pub const fn contents(&self) -> &DiffContents {
        &self.contents
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stack_diff_path_names_the_host_and_the_stack() {
        assert_eq!(
            stack_diff_path("jao-server", "web"),
            "/v1/hosts/jao-server/stacks/web/diff"
        );
    }

    #[test]
    fn a_diff_with_an_unknown_member_still_reads() {
        let text = r#"{"commits":{"target":"abc1234","reported":null,"later":1},
            "difference":{"kind":"same","reported":null,"details":[]},
            "contents":{"composes":{"desired":{"text":"a","missing":null},"running":{"text":null,"missing":"x"}},
            "overrides":{"tailnet":"t.ts.net","source":"tailscale","nodes":[]}},"extra":true}"#;
        let read: StackDiff = serde_json::from_str(text).unwrap();
        assert_eq!(read.difference().kind(), DifferenceKind::Same);
    }
}
