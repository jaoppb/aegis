//! `GET /v1/hosts/{host}/stacks/{stack}/diff`: what the target commit declares for one stack
//! against what its host last reported, with the override Aegis renders.
//!
//! Nothing here reaches the host: the answer is made of the controller's own view (the loaded
//! target and the last report of the host) and of two files its git store holds. Every compose
//! text goes through [`redacted`](crate::compare), and the override carries the placeholder of
//! the auth key, never a minted one.

use std::sync::{Arc, OnceLock};

use aegis_api::version_1::{
    ComposeText, DiffCommits, DiffComposes, DiffContents, DiffOverrides, Difference,
    DifferenceKind, NodeOverride, ProblemKind, STACK_DIFF_PATH, StackDiff, StackStatus,
    StatusReport, TailnetSource,
};
use aegis_application::{
    CommitFiles, Exposure, Goal, KeyUse, SidecarSpec, TaggedNode, TailnetNames,
};
use aegis_domain::{
    CommitSha, Host, HostName, RepoPath, Stack, StackName, StackState, TailnetName,
};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;

use super::Shared;
use crate::api::documented::{Conflict, Malformed, NotFound, OperatorCalls};
use crate::api::extract::Named;
use crate::api::refusal::{Refusal, malformed, no_such_host};
use crate::api::wire::rejection_status;
use crate::compare::classify;
use crate::compare::redacted;
use crate::tailscale::TailscaleApi;

/// The tailnet name an override is rendered with when the controller cannot learn the real one.
const PLACEHOLDER_TAILNET: &str = "tailnet.ts.net";

/// The compose file of a stack.
const COMPOSE_FILE: &str = "compose.yaml";

/// Where the controller reads the name of the tailnet from, once, and what it learned.
#[derive(Default)]
pub(super) struct Tailnet {
    reader: OnceLock<TailscaleApi>,
    name: OnceLock<TailnetName>,
}

impl Tailnet {
    /// Read the name of the tailnet with `reader`.
    pub(super) fn read_with(&self, reader: TailscaleApi) {
        drop(self.reader.set(reader));
    }

    /// The name of the tailnet, when it has been learned: no call to Tailscale.
    pub(super) fn cached(&self) -> Option<&TailnetName> {
        self.name.get()
    }

    /// The name of the tailnet, when it can be learned.
    pub(super) async fn name(&self) -> Option<TailnetName> {
        match self.name.get() {
            Some(known) => Some(known.clone()),
            None => self.learn().await,
        }
    }

    async fn learn(&self) -> Option<TailnetName> {
        let learned = self.reader.get()?.tailnet().await.ok()?;
        Some(self.name.get_or_init(|| learned).clone())
    }
}

/// What the diff handler works with: the controller's state and the git store.
pub(super) struct Diffing<Files> {
    shared: Arc<Shared>,
    files: Arc<Files>,
}

impl<Files> Clone for Diffing<Files> {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            files: Arc::clone(&self.files),
        }
    }
}

/// The `{host}` and `{stack}` of the route.
#[derive(Debug, Deserialize)]
pub(super) struct StackAddress {
    host: String,
    stack: String,
}

/// The stack of the route, named by valid names.
struct Subject {
    host: HostName,
    stack: StackName,
}

impl StackAddress {
    fn subject(&self) -> Result<Subject, Refusal> {
        Ok(Subject {
            host: HostName::new(&self.host).map_err(|error| malformed(&error))?,
            stack: StackName::new(&self.stack).map_err(|error| malformed(&error))?,
        })
    }
}

impl Subject {
    fn directory(&self) -> RepoPath {
        let host = RepoPath::hosts_root().listed(self.host.as_str());
        host.listed(self.stack.as_str())
    }
}

/// The routes of the diff resource, to be served behind the operator check.
pub(super) fn routes<Files>(shared: Arc<Shared>, files: Arc<Files>) -> Router
where
    Files: CommitFiles + Send + Sync + 'static,
{
    Router::new()
        .route(STACK_DIFF_PATH, get(diff::<Files>))
        .with_state(Diffing { shared, files })
}

/// What the controller knows of the stack: the target, the host's last report and where the stack
/// stands in both.
struct Known {
    goal: Goal,
    report: Option<StatusReport>,
    subject: Subject,
}

impl Known {
    fn declared(&self) -> Option<&Stack> {
        let hosts = self.goal.outcome().state().hosts().iter();
        let mut named = hosts.filter(|each| *each.name() == self.subject.host);
        let host = named.next()?;
        host.stacks()
            .iter()
            .find(|each| *each.name() == self.subject.stack)
    }

    fn rejected(&self) -> Option<StackStatus> {
        let directory = self.subject.directory();
        let mut found = self.goal.outcome().rejected().iter();
        let rejection = found.find(|each| *each.directory() == directory)?;
        Some(rejection_status(rejection))
    }

    fn reported(&self) -> Option<&StackStatus> {
        let directory = self.subject.directory();
        let stacks = self.report.as_ref()?.stacks().iter();
        let mut named = stacks.filter(|each| each.directory() == directory.as_str());
        named.next()
    }

    fn knows_host(&self, shared: &Shared) -> bool {
        let hosts = self.goal.outcome().state().hosts().iter();
        let declared = hosts.map(Host::name).any(|name| *name == self.subject.host);
        declared || self.report.is_some() || shared.agents.contains_key(&self.subject.host)
    }
}

fn not_ready() -> Refusal {
    let detail = "no commit has loaded yet";
    Refusal::new(StatusCode::CONFLICT, ProblemKind::NotReady, &detail)
}

fn no_such_stack() -> Refusal {
    let detail = "neither the target commit nor the host's report has that stack";
    Refusal::new(StatusCode::NOT_FOUND, ProblemKind::NoSuchStack, &detail)
}

impl Shared {
    /// What the controller knows of the stack of `subject`, or why there is a refusal.
    fn known(&self, subject: Subject) -> Result<Known, Refusal> {
        let book = self.book();
        let goal = book.fleet.goal().cloned().ok_or_else(not_ready)?;
        let report = book.reports.get(&subject.host).cloned();
        drop(book);
        let known = Known {
            goal,
            report,
            subject,
        };
        known
            .knows_host(self)
            .then_some(())
            .ok_or_else(no_such_host)?;
        let present = known.declared().is_some() || known.rejected().is_some();
        (present || known.reported().is_some())
            .then_some(known)
            .ok_or_else(no_such_stack)
    }
}

/// How the report of the host differs from the target for the stack.
fn difference(known: &Known) -> Difference {
    let reported = known.reported();
    let state = reported.map(StackStatus::state);
    let details = reported.map_or_default(|each| each.details().to_vec());
    if let Some(stack) = known.declared() {
        let kind = match known.report {
            Some(_) => classify(stack.policy().state(), reported),
            None => DifferenceKind::NoReport,
        };
        return Difference::new(kind, state).with_details(details);
    }
    let undeclared = || Difference::new(DifferenceKind::Undeclared, state).with_details(details);
    known.rejected().map_or_else(undeclared, |rejected| {
        Difference::new(DifferenceKind::Rejected, state).with_details(rejected.details().to_vec())
    })
}

fn commits(known: &Known) -> DiffCommits {
    let reported = known.report.as_ref().map(|each| each.commit().to_owned());
    DiffCommits::new(known.goal.commit().as_str(), reported)
}

/// The text of a compose file, without its values, or why it cannot be shown.
fn shown(text: &str) -> ComposeText {
    redacted(text).map_or_else(
        |_| ComposeText::missing("the compose file cannot be read as YAML"),
        ComposeText::shown,
    )
}

fn desired(known: &Known) -> ComposeText {
    let missing = || ComposeText::missing("the target commit does not declare the stack");
    known
        .declared()
        .map_or_else(missing, |stack| shown(stack.compose_source().as_str()))
}

/// The compose file of the commit the host reported, read from the controller's git store.
async fn running<Files: CommitFiles + Sync>(known: &Known, files: &Files) -> ComposeText {
    let Some(report) = &known.report else {
        return ComposeText::missing("the host has not reported yet");
    };
    let Ok(commit) = CommitSha::new(report.commit()) else {
        return ComposeText::missing("the host reported a commit that is not a commit");
    };
    let Ok(file) = known.subject.directory().join(COMPOSE_FILE) else {
        return ComposeText::missing("the stack has no compose file path");
    };
    let read = files.file_at(&commit, &file).await;
    read.map_or_else(
        |_| ComposeText::missing("the controller's repository has no such file at that commit"),
        |text| shown(&text),
    )
}

fn node_override(asked: &TaggedNode, tailnet: &TailnetName) -> NodeOverride {
    let spec = SidecarSpec::new(asked.node(), tailnet.clone()).with_images(asked.images().clone());
    let rendered = spec.render(KeyUse::Fresh);
    let caddyfile = rendered.caddyfile().map(|each| each.as_str().to_owned());
    NodeOverride::new(
        asked.node().hostname().to_string(),
        rendered.compose().as_str(),
        caddyfile,
    )
}

/// The overrides Aegis renders for the nodes of the stack, when the target declares it active.
async fn overrides(known: &Known, names: &Tailnet) -> DiffOverrides {
    let learned = names.name().await;
    let source = learned
        .as_ref()
        .map_or(TailnetSource::Placeholder, |_| TailnetSource::Tailscale);
    let tailnet = learned.or_else(|| TailnetName::new(PLACEHOLDER_TAILNET).ok());
    let Some(tailnet) = tailnet else {
        return DiffOverrides::new(PLACEHOLDER_TAILNET, TailnetSource::Placeholder, Vec::new());
    };
    let active = known
        .declared()
        .filter(|stack| stack.policy().state() == StackState::Active);
    let asked = active.and_then(|stack| Exposure::for_policy(stack.policy()));
    let nodes = asked.map_or_default(|exposure| exposure.each());
    let rendered = nodes.iter().map(|each| node_override(each, &tailnet));
    DiffOverrides::new(tailnet.as_str(), source, rendered.collect())
}

#[utoipa::path(
    get,
    path = STACK_DIFF_PATH,
    operation_id = "diff_stack",
    tag = "operator",
    params(
        ("host" = String, Path, description = "The host of the stack."),
        ("stack" = String, Path, description = "The stack."),
    ),
    responses(
        (status = 200, description = "What the target declares for the stack against what its host last reported, with the compose texts (their `environment` and `build.args` values removed) and the override Aegis renders.", body = StackDiff),
        OperatorCalls, Malformed, NotFound, Conflict,
    ),
)]
pub(super) async fn diff<Files>(
    State(diffing): State<Diffing<Files>>,
    address: Named<StackAddress>,
) -> Result<Json<StackDiff>, Refusal>
where
    Files: CommitFiles + Send + Sync + 'static,
{
    let subject = address.into_inner().subject()?;
    let known = diffing.shared.known(subject)?;
    let composes = DiffComposes::new(desired(&known), running(&known, &*diffing.files).await);
    let tailnet = &diffing.shared.memory.observed.tailnet;
    let overrides = overrides(&known, tailnet).await;
    let contents = DiffContents::new(composes, overrides);
    Ok(Json(StackDiff::new(
        commits(&known),
        difference(&known),
        contents,
    )))
}
