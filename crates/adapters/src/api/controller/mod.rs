//! The controller's side of the API: `PUT /v1/hosts/{host}/status` and `GET /v1/fleet`, and the
//! loop that polls the repository and tells the agents to converge.
//!
//! The view of the fleet is derived: a restart looks at the repository again and tells every agent
//! again, and a reconcile is idempotent. Only the event history is kept, in `SQLite` (a file in
//! `AEGIS_STATE_DIR`, else memory).

mod approvals;
mod binding;
mod changes;
mod diff;
mod document;
mod drift;
mod events;
mod history;
mod markers;
mod orchestration;
mod restore;
mod served;
mod stream;
mod sync;
mod tagging;
mod updates;
mod vigil;
mod webhook;

pub use binding::Binding;
pub(super) use binding::{mint_failed, purge_failed};
pub use changes::{FleetChanges, FleetPart, FleetParts};
pub use document::controller_document;

use super::documented::{AgentCalls, AnyCalls, Malformed, TooLarge};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::Routes;
use super::extract::{Calling, Named, Sent};
use super::refusal::{Refusal, malformed, no_such_host};
use super::wire::rejection_status;
use super::{ApiClient, ClientError};
use crate::http::BaseUrl;
use crate::sqlite_history::SqliteChronicle;
use crate::tailscale::TailscaleApi;
use aegis_api::version_1::{
    Agent, Confirmation, ControllerStatus, Drifted, EVENTS_QUERY, EventStatus, FLEET_PATH,
    HOST_STATUS_PATH, HostStatus, InvalidCommit, MAX_REPLY_BYTES, ProblemKind, StatusReport,
    TargetStatus,
};
use aegis_application::{
    Answer, Approvals, CallFailure, Caller, CommitFiles, Confirmed, Entries, Entry, FailureKind,
    Fleet, Forge, Goal, Invalid, MintLimits, Notice, Observe, Publisher, Registry, Tagging,
    UpdateScan,
};
use aegis_domain::{CommitSha, HostName, HostNames, RepoPath, Secret};
use axum::extract::{DefaultBodyLimit, FromRequestParts, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use changes::Changes;
use orchestration::{Orchestrator, Traced, orchestrator};
use updates::Looked;
pub use updates::Upkeep;
use vigil::Vigil;

/// Where the agent of one host listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAddress {
    host: HostName,
    base: BaseUrl,
}

impl AgentAddress {
    /// The agent of `host` listens at `base`.
    #[must_use]
    pub const fn new(host: HostName, base: BaseUrl) -> Self {
        Self { host, base }
    }
}

/// What the controller knows and may change from several tasks.
struct Book {
    fleet: Fleet,
    reports: BTreeMap<HostName, StatusReport>,
    flying: BTreeSet<HostName>,
    failures: BTreeMap<HostName, String>,
}

impl Book {
    /// Keep what an agent reported, and count it as a confirmation when it is for the target.
    /// Whether that changed what the status says of the host.
    fn record(&mut self, confirmed: &Confirmed<StatusReport>) -> bool {
        let host = confirmed.host();
        let was_confirmed = self.fleet.is_confirmed(host);
        self.fleet.acknowledge(host, confirmed.commit());
        let newly_confirmed = was_confirmed != self.fleet.is_confirmed(host);
        let recovered = self.failures.remove(host).is_some();
        let report = confirmed.report().clone();
        let previous = self.reports.insert(host.clone(), report);
        newly_confirmed || recovered || previous.as_ref() != Some(confirmed.report())
    }

    /// The call to `host` is over, and a new one may start.
    fn release(&mut self, host: &HostName) {
        self.flying.remove(host);
    }

    /// A probe of `host` failed: it no longer counts as confirmed, and the reason is kept.
    /// Whether that changed what the status says of the host.
    fn lapse(&mut self, host: &HostName, failure: &CallFailure) -> bool {
        self.release(host);
        let was_confirmed = self.fleet.is_confirmed(host);
        self.fleet.lapse(host);
        let failed_anew = self.fail(host, failure);
        was_confirmed || failed_anew
    }

    /// The reconcile call to `host` ended: either its report counts, or the reason is kept.
    /// Whether that changed what the status says of the host.
    fn settle(&mut self, host: &HostName, answer: Answer<StatusReport>) -> bool {
        self.release(host);
        match answer {
            Ok(confirmed) => self.record(&confirmed),
            Err(failure) => self.fail(host, &failure),
        }
    }

    /// Keep why the last call to `host` failed. Whether the reason differs from the one kept.
    fn fail(&mut self, host: &HostName, failure: &CallFailure) -> bool {
        let reason = failure.to_string();
        let previous = self.failures.insert(host.clone(), reason.clone());
        previous != Some(reason)
    }
}

/// The shared state: the book and the agent clients, by host name.
pub(super) struct Shared {
    book: Mutex<Book>,
    agents: BTreeMap<HostName, ApiClient>,
    /// What the controller remembers besides the book.
    memory: Memory,
    /// Where each change of what the fleet answer is built from is announced.
    changes: Changes,
}

/// What the controller remembers in memory besides the book: the keys minted and the requests
/// refused, and what the last look at the registries found.
struct Memory {
    vigil: Mutex<Vigil>,
    observed: Observed,
    /// A webhook arrived: the poll loop looks now instead of sleeping on.
    wake: tokio::sync::Notify,
    /// What the agents did, kept by `SQLite`; opened in memory when nothing opened it first.
    history: tokio::sync::OnceCell<SqliteChronicle>,
}

/// What the controller looked at: the registries and the tailnet's approvals.
#[derive(Default)]
struct Observed {
    looked: Mutex<Option<Looked>>,
    approving: approvals::Approving,
    retagging: tagging::Retagging,
    tailnet: diff::Tailnet,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Shared")
    }
}

impl Shared {
    /// What a reconcile answer is worth: a report about the host that was asked, or why not.
    fn judge(
        &self,
        host: &HostName,
        answer: Result<StatusReport, ClientError>,
    ) -> Answer<StatusReport> {
        let report =
            answer.map_err(|error| CallFailure::new(kind_of(&error), &describe(&error)))?;
        let asked = report.host() == host.as_str();
        let other = || CallFailure::new(FailureKind::WrongHost, &"the agent reported another host");
        asked.then_some(()).ok_or_else(other)?;
        self.verify(report)
            .map_err(|flaw| CallFailure::new(FailureKind::Unverified, &flaw))
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether no commit has loaded yet.
    fn awaits_commit(&self) -> bool {
        self.book().fleet.goal().is_none()
    }

    fn looked(&self) -> MutexGuard<'_, Option<Looked>> {
        self.memory
            .observed
            .looked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn vigil(&self) -> MutexGuard<'_, Vigil> {
        self.memory
            .vigil
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The host an agent serves: the host its node name stands for (see [`Caller::hosts`]) that
    /// the controller has an agent for. An operator serves none.
    fn host_of(&self, caller: &Caller) -> Result<HostName, Refusal> {
        let mut hosts = caller.hosts().into_iter();
        let served = hosts.find(|host| self.agents.contains_key(host));
        served.ok_or_else(|| wrong_host("the caller is not the agent of a host of this controller"))
    }

    fn mapped(&self) -> HostNames {
        self.agents.keys().cloned().collect()
    }

    /// A report about a known host and a well-formed commit.
    fn verify(&self, report: StatusReport) -> Result<Confirmed<StatusReport>, Flaw> {
        let host = HostName::new(report.host()).map_err(Flaw::Malformed)?;
        let commit = CommitSha::new(report.commit()).map_err(Flaw::Malformed)?;
        let known = self.agents.contains_key(&host);
        known.then_some(()).ok_or(Flaw::UnknownHost)?;
        Ok(Confirmed::new(host, commit, report))
    }

    /// The history of events, opened in memory when nobody opened it.
    async fn chronicle(&self) -> Option<&SqliteChronicle> {
        let opened = self
            .memory
            .history
            .get_or_try_init(SqliteChronicle::in_memory)
            .await;
        opened.ok()
    }

    /// Announce the events of each host `entries` are about.
    fn announce_events(&self, entries: &Entries) {
        let hosts: BTreeSet<&HostName> = entries.iter().map(Entry::host).collect();
        let parts = hosts.into_iter().cloned().map(FleetPart::Events);
        self.changes.announce(parts);
    }

    /// Keep `entries` in the history in a task of its own, so a call never waits for the store.
    fn remember(self: &Arc<Self>, entries: Entries) {
        drop(tokio::spawn(store(Arc::clone(self), entries)));
    }

    /// The newest `shown` events of `host`, or of every host.
    async fn events(&self, host: Option<&HostName>, shown: usize) -> Vec<EventStatus> {
        match self.chronicle().await {
            Some(chronicle) => history::shown(chronicle, host, shown).await,
            None => Vec::new(),
        }
    }

    /// The whole fleet, as an operator sees it, with the newest `shown` events of each host.
    async fn snapshot(&self, shown: usize) -> ControllerStatus {
        let events = self.events(None, shown).await;
        let reading = self.approvals().await;
        let refused = self.vigil().refused(None);
        let book = self.book();
        let target = book.fleet.goal().map(target_status);
        let served = self.served(book.fleet.goal());
        let everyone: Vec<&HostName> = book.reports.keys().collect();
        let mut drift = drift_among(&book, &everyone);
        drift.extend(self.tag_drift(None));
        let status = ControllerStatus::new(target, self.host_statuses(&book)).with_served(served);
        let status = status.with_refusals(refused).with_drift(drift);
        let status = approvals::shown(status.with_events(events), reading, None);
        match book.fleet.notice() {
            Notice::Clear => status,
            Notice::Unloadable(found) => status.with_invalid(invalid_commit(found)),
            Notice::Unreachable(reason) => status.with_fetch_error(reason.to_string()),
        }
    }

    /// What an agent sees: the target with the rejected stacks of its own host, its own status and
    /// its own refusals, and nothing about the other hosts.
    async fn snapshot_for(&self, host: &HostName, shown: usize) -> ControllerStatus {
        let events = self.events(Some(host), shown).await;
        let reading = self.approvals().await;
        let refused = self.vigil().refused(Some(host));
        let book = self.book();
        let target = book.fleet.goal().map(|goal| own_target(goal, host));
        let own = vec![self.host_status(&book, host)];
        let mut drift = drift_among(&book, &[host]);
        drop(book);
        drift.extend(self.tag_drift(Some(host)));
        let status = ControllerStatus::new(target, own).with_refusals(refused);
        let status = status.with_drift(drift).with_events(events);
        approvals::shown(status, reading, Some(host))
    }

    fn host_statuses(&self, book: &Book) -> Vec<HostStatus> {
        let declared = book.fleet.goal().into_iter().flat_map(declared_hosts);
        let mut names: BTreeSet<HostName> = declared.collect();
        names.extend(self.agents.keys().cloned());
        let statuses = names.iter().map(|host| self.host_status(book, host));
        statuses.collect()
    }

    fn host_status(&self, book: &Book, host: &HostName) -> HostStatus {
        let agent = match self.agents.get(host) {
            Some(_) => Agent::Mapped,
            None => Agent::Unmapped,
        };
        let confirmation = confirmation_of(book, host);
        let status = HostStatus::new(host.as_str(), agent, confirmation);
        match book.reports.get(host) {
            Some(report) => status.with_report(report.clone()),
            None => status,
        }
    }
}

/// Keep `entries` in the history of `shared`.
async fn store(shared: Arc<Shared>, entries: Entries) {
    let Some(chronicle) = shared.chronicle().await else {
        tracing::warn!("the event history is not open");
        return;
    };
    if history::keep(chronicle, &entries).await {
        shared.announce_events(&entries);
    }
}

/// The hosts and stacks whose last report differs from the target, among `hosts`.
fn drift_among(book: &Book, hosts: &[&HostName]) -> Vec<Drifted> {
    let reports = hosts.iter().filter_map(|host| book.reports.get(*host));
    let target = book.fleet.goal().map(|goal| goal.commit().as_str());
    let found = reports.flat_map(|report| drift::drift_of(report, target));
    found.collect()
}

/// Whether `host` confirmed the target, and if not, whether the last call to it failed.
fn confirmation_of(book: &Book, host: &HostName) -> Confirmation {
    if book.fleet.is_confirmed(host) {
        return Confirmation::Confirmed;
    }
    let failure = book.failures.get(host);
    failure.map_or(Confirmation::Pending, |reason| {
        Confirmation::Failing(reason.clone())
    })
}

/// What is wrong with a report an agent sent.
#[derive(Debug, thiserror::Error)]
enum Flaw {
    /// The host or the commit of the report is not well-formed.
    #[error("the report is malformed: {0}")]
    Malformed(aegis_domain::ValueError),
    /// The controller has no agent for the host of the report.
    #[error("the report is about a host the controller has no agent for")]
    UnknownHost,
}

/// The refusal of a report an agent pushed with a [`Flaw`].
fn flawed(flaw: &Flaw) -> Refusal {
    match flaw {
        Flaw::Malformed(error) => malformed(error),
        Flaw::UnknownHost => no_such_host(),
    }
}

/// A caller that is the agent of no host of the controller, or of another host than it names.
fn wrong_host(detail: &'static str) -> Refusal {
    Refusal::new(StatusCode::FORBIDDEN, ProblemKind::WrongHost, &detail)
}

/// The host a request is for: the host in the path of the route, which must be the host the
/// calling agent serves (`403` for a caller that serves none, or serves another host).
pub(super) struct OwnHost(HostName);

impl FromRequestParts<Arc<Shared>> for OwnHost {
    type Rejection = Refusal;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        shared: &Arc<Shared>,
    ) -> Result<Self, Refusal> {
        let caller = Calling::from_request_parts(parts, shared).await?;
        let served = shared.host_of(&caller.into_inner())?;
        let named = Named::<String>::from_request_parts(parts, shared).await?;
        (named.into_inner() == served.as_str())
            .then_some(Self(served))
            .ok_or_else(|| wrong_host("the path names another host than the caller's"))
    }
}

/// Verify a report the agent of `host` pushed, then record it. The report names the host of its
/// path.
fn accept(shared: &Shared, host: &HostName, report: StatusReport) -> Result<(), Refusal> {
    let agreed = report.host() == host.as_str();
    let other = || malformed(&"the body names another host than the path");
    agreed.then_some(()).ok_or_else(other)?;
    let verified = shared.verify(report).map_err(|flaw| flawed(&flaw))?;
    let changed = shared.book().record(&verified);
    let part = changed.then(|| FleetPart::Host(host.clone()));
    shared.changes.announce(part);
    Ok(())
}

/// What kind of failure a call came to, for the log.
fn kind_of(error: &ClientError) -> FailureKind {
    match error {
        ClientError::Refused(_) => FailureKind::Status,
        ClientError::Transport(cause) if cause.is_timeout() => FailureKind::Timeout,
        ClientError::Transport(cause) if cause.is_connect() => FailureKind::Unreachable,
        ClientError::TooLarge => FailureKind::TooLarge,
        ClientError::Undecodable => FailureKind::Undecodable,
        ClientError::Transport(_) => FailureKind::Other,
    }
}

/// Why a call failed, without the agent's URL: the status is readable by every agent.
fn describe(error: &ClientError) -> String {
    match error {
        ClientError::Refused(problem) => {
            format!(
                "the agent answered {} {}",
                problem.status(),
                problem.title()
            )
        }
        ClientError::Transport(cause) if cause.is_timeout() => "the agent timed out".to_owned(),
        ClientError::Transport(cause) if cause.is_connect() => {
            "the agent is unreachable".to_owned()
        }
        ClientError::TooLarge => "the agent reply is too large".to_owned(),
        ClientError::Undecodable => "the agent reply cannot be read".to_owned(),
        ClientError::Transport(_) => "the call to the agent failed".to_owned(),
    }
}

fn invalid_commit(found: &Invalid) -> InvalidCommit {
    let details = found.violations().iter().map(ToString::to_string);
    InvalidCommit::new(found.commit().as_str(), details.collect())
}

fn declared_hosts(goal: &Goal) -> impl Iterator<Item = HostName> + '_ {
    let hosts = goal.outcome().state().hosts().iter();
    hosts.map(|host| host.name().clone())
}

fn target_status(goal: &Goal) -> TargetStatus {
    let rejected = goal.outcome().rejected().iter().map(rejection_status);
    TargetStatus::new(goal.commit().as_str(), rejected.collect())
}

/// The target as the agent of `host` sees it: only the stacks rejected under `hosts/<host>/`.
fn own_target(goal: &Goal, host: &HostName) -> TargetStatus {
    let root = RepoPath::hosts_root().listed(host.as_str());
    let rejected = goal.outcome().rejected().iter();
    let own = rejected.filter(|found| found.directory().is_within(&root));
    TargetStatus::new(goal.commit().as_str(), own.map(rejection_status).collect())
}

#[utoipa::path(
    put,
    path = HOST_STATUS_PATH,
    operation_id = "report_status",
    tag = "agent",
    params(("host" = String, Path, description = "The host the report is of.")),
    request_body = StatusReport,
    responses(
        (status = 204, description = "The report was kept."),
        AgentCalls, Malformed, TooLarge,
    ),
)]
pub(super) async fn receive(
    State(shared): State<Arc<Shared>>,
    OwnHost(host): OwnHost,
    sent: Sent<StatusReport>,
) -> Result<StatusCode, Refusal> {
    accept(&shared, &host, sent.into_inner())?;
    Ok(StatusCode::NO_CONTENT)
}

/// How many events each host shows, from `?events=N`; the default when the query has no valid one.
fn shown_in(query: Option<&str>) -> usize {
    let pairs = query.unwrap_or_default().split('&');
    let prefix = format!("{EVENTS_QUERY}=");
    let mut named = pairs.filter_map(|pair| pair.strip_prefix(prefix.as_str()));
    let number = named.find_map(|value| value.parse::<usize>().ok());
    number.unwrap_or(history::DEFAULT_SHOWN)
}

/// The whole status for an operator, and the agent's own part for an agent.
#[utoipa::path(
    get,
    path = FLEET_PATH,
    operation_id = "fleet",
    tags = ["agent", "operator"],
    params(("events" = Option<usize>, Query, description = "How many events each host shows.")),
    responses(
        (status = 200, description = "The whole status for an operator, the agent's own part for an agent.", body = ControllerStatus),
        AnyCalls,
    ),
)]
pub(super) async fn snapshot(
    State(shared): State<Arc<Shared>>,
    caller: Calling,
    RawQuery(query): RawQuery,
) -> Result<Json<ControllerStatus>, Refusal> {
    let shown = shown_in(query.as_deref());
    let caller = caller.into_inner();
    match caller {
        Caller::Operator => Ok(Json(shared.snapshot(shown).await)),
        Caller::Agent(_) => {
            let host = shared.host_of(&caller)?;
            Ok(Json(shared.snapshot_for(&host, shown).await))
        }
    }
}

/// The controller: what it knows of the repository and the fleet, and the way it tells agents.
pub struct Hub {
    shared: Arc<Shared>,
    syncer: Arc<Orchestrator>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Hub")
    }
}

impl Hub {
    /// A controller that can reach the agents at `addresses`.
    ///
    /// # Errors
    ///
    /// Returns a [`ClientError`] when an HTTP client cannot be built.
    pub fn new(addresses: &[AgentAddress]) -> Result<Self, ClientError> {
        Self::limited(addresses, MintLimits::standard())
    }

    /// A controller that can reach the agents at `addresses` and mints keys within `limits`.
    ///
    /// # Errors
    ///
    /// The same as [`Hub::new`].
    pub fn limited(addresses: &[AgentAddress], limits: MintLimits) -> Result<Self, ClientError> {
        let ready = addresses.iter().map(client_for);
        let ready = ready.collect::<Result<Vec<_>, _>>()?;
        let clients: Clients = ready.into_iter().collect();
        let book = Book {
            fleet: Fleet::default(),
            reports: BTreeMap::new(),
            flying: BTreeSet::new(),
            failures: BTreeMap::new(),
        };
        let shared = Shared {
            book: Mutex::new(book),
            agents: clients.0,
            memory: Memory {
                vigil: Mutex::new(Vigil::new(limits)),
                observed: Observed::default(),
                wake: tokio::sync::Notify::new(),
                history: tokio::sync::OnceCell::new(),
            },
            changes: Changes::default(),
        };
        let shared = Arc::new(shared);
        let syncer = Arc::new(orchestrator(&shared));
        Ok(Self { shared, syncer })
    }

    /// Keep the event history in `chronicle` instead of in memory. Call it before the first
    /// reconcile; a history that is already open stays.
    pub fn keep_history(&self, chronicle: SqliteChronicle) {
        drop(self.shared.memory.history.set(chronicle));
    }

    /// Read what the tailnet approved of the advertised routes and exit nodes with `reader`, for
    /// `GET /v1/fleet`. Without it the status has no approvals.
    pub fn read_approvals(&self, reader: Approvals<TailscaleApi>) {
        self.shared.memory.observed.approving.set_reader(reader);
    }

    /// Set the tags of the devices that differ from git with `tagging`, after each look at the
    /// repository. Without it no device is retagged.
    pub fn retag_with(&self, tagging: Tagging<TailscaleApi>) {
        self.shared.memory.observed.retagging.set_tagging(tagging);
    }

    /// Read the name of the tailnet with `reader`, for the override of `GET
    /// /v1/hosts/{host}/stacks/{stack}/diff`. Without it the override shows a placeholder name.
    pub fn read_tailnet(&self, reader: TailscaleApi) {
        self.shared.memory.observed.tailnet.read_with(reader);
    }

    /// Subscribe to which parts of the `GET /v1/fleet` answer of an operator change from now on.
    #[must_use]
    pub fn changes(&self) -> FleetChanges {
        self.shared.changes.subscribe()
    }

    /// How the routes of the sidecar enrolment and of the node deletion bind a request to the
    /// agent that makes it.
    #[must_use]
    pub fn binding(&self) -> Binding {
        Binding::new(Arc::clone(&self.shared))
    }

    /// `PUT /v1/hosts/{host}/status` and `GET /v1/fleet`, to be served behind the tag check (which
    /// answers `403` or `503`). `PUT` answers `204`, `400` for a malformed commit or a body that
    /// names another host than the path, and `403` for a caller that is no mapped agent or a path
    /// for another host; `GET` answers a [`ControllerStatus`], the whole fleet for an operator and
    /// the caller's own host for an agent.
    pub fn routes(&self) -> Router {
        self.read_routes().merge(self.report_routes())
    }

    /// `GET /v1/fleet` alone: the status an operator reads, answering a [`ControllerStatus`].
    pub fn read_routes(&self) -> Router {
        Router::new()
            .route(FLEET_PATH, get(snapshot))
            .with_state(Arc::clone(&self.shared))
    }

    /// `PUT /v1/hosts/{host}/status` alone: the reports of agents, answering `204`, `400` for a
    /// malformed commit or a body that names another host than the path, and `403` for a caller
    /// that is no mapped agent or a path for another host. A body over [`MAX_REPLY_BYTES`] is
    /// refused.
    pub fn report_routes(&self) -> Router {
        Router::new()
            .route(HOST_STATUS_PATH, put(receive))
            .layer(DefaultBodyLimit::max(MAX_REPLY_BYTES))
            .with_state(Arc::clone(&self.shared))
    }

    /// Every route of a controller, grouped by who may call it: the `agents` routes (and the
    /// reports of agents) are for the tagged peer alone, `GET /v1/fleet` is for an agent or an
    /// operator, and the sync routes, which look at the repository with `poller`, are for an
    /// operator alone.
    pub fn grouped<Obs>(&self, agents: Router, poller: Arc<Obs>) -> Routes
    where
        Obs: Observe + CommitFiles + Send + Sync + 'static,
    {
        Routes::default()
            .tagged(self.report_routes().merge(agents))
            .either(self.read_routes())
            .operators(
                self.diff_routes(Arc::clone(&poller))
                    .merge(self.sync_routes(poller))
                    .merge(self.update_routes())
                    .merge(self.restore_routes())
                    .merge(self.marker_routes())
                    .merge(self.event_routes())
                    .merge(self.stream_routes()),
            )
    }

    /// The sync routes, which look at the repository with `poller` when asked and make the agents
    /// converge: `POST /v1/syncs` for every host and `POST /v1/hosts/{host}/syncs` for one. They
    /// are to be served behind the operator check (which answers `403` or `503`); the answers are
    /// listed with [`aegis_api::version_1::SYNCS_PATH`].
    pub fn sync_routes<Obs>(&self, poller: Arc<Obs>) -> Router
    where
        Obs: Observe + Send + Sync + 'static,
    {
        sync::routes(Arc::clone(&self.syncer), Arc::clone(&self.shared), poller)
    }

    /// `GET /v1/hosts/{host}/stacks/{stack}/diff`, which compares the target with the last report
    /// of the host, reading the compose file of the reported commit from `files`. It is to be
    /// served behind the operator check.
    pub fn diff_routes<Files>(&self, files: Arc<Files>) -> Router
    where
        Files: CommitFiles + Send + Sync + 'static,
    {
        diff::routes(Arc::clone(&self.shared), files)
    }

    /// The restore routes, which carry an operator's calls to the agent of the host: the archives
    /// of a volume, one archive streamed back still encrypted, and a restoration whose body is
    /// the plain archive. They are to be served behind the operator check; the answers are listed
    /// with [`aegis_api::version_1::ARCHIVES_PATH`] and its neighbours.
    pub fn restore_routes(&self) -> Router {
        restore::routes(Arc::clone(&self.shared))
    }

    /// The marker routes, which carry an operator's calls to the agent of the host: the commits it
    /// rolled back, and the clearing of one. They are to be served behind the operator check; the
    /// answers are listed with [`aegis_api::version_1::HOST_MARKERS_PATH`] and its neighbour.
    pub fn marker_routes(&self) -> Router {
        markers::routes(Arc::clone(&self.shared))
    }

    /// `GET /v1/events`, which answers a page of the event history, newest first. It is to be
    /// served behind the operator check.
    pub fn event_routes(&self) -> Router {
        events::routes(Arc::clone(&self.shared))
    }

    /// `GET /v1/fleet/changes`, which streams the fleet and each part of it that changes (see
    /// [`aegis_api::version_1::FleetChange`]). It is to be served behind the operator check.
    pub fn stream_routes(&self) -> Router {
        stream::routes(Arc::clone(&self.shared))
    }

    /// `GET /v1/updates`, which answers the [`aegis_api::version_1::UpdatesStatus`] of the last
    /// look at the registries. It is to be served behind the operator check.
    pub fn update_routes(&self) -> Router {
        updates::routes(Arc::clone(&self.shared))
    }

    /// Look at the registries once for newer images of the services of the newest good commit and
    /// keep what was found. Nothing happens before a commit has loaded.
    pub async fn check_updates<Reg: Registry + Sync>(&self, scan: &UpdateScan<Reg>) {
        updates::check(&self.shared, scan).await;
    }

    /// [`Hub::check_updates`] once a commit has loaded and then every `interval`, forever.
    pub async fn watch_updates<Reg: Registry + Sync>(
        &self,
        scan: &UpdateScan<Reg>,
        interval: Duration,
    ) -> Infallible {
        updates::watch(&self.shared, scan, interval).await
    }

    /// Look at the registries once like [`Hub::check_updates`], then put the newer images into
    /// pull requests of the repository.
    pub async fn bump_updates<Reg, Publish, Frg>(&self, upkeep: &Upkeep<Reg, Publish, Frg>)
    where
        Reg: Registry + Sync,
        Publish: Publisher + Sync,
        Frg: Forge + Sync,
    {
        updates::check_bumping(&self.shared, upkeep).await;
    }

    /// [`Hub::bump_updates`] once a commit has loaded and then every `interval`, forever.
    pub async fn watch_bumping<Reg, Publish, Frg>(
        &self,
        upkeep: &Upkeep<Reg, Publish, Frg>,
        interval: Duration,
    ) -> Infallible
    where
        Reg: Registry + Sync,
        Publish: Publisher + Sync,
        Frg: Forge + Sync,
    {
        updates::watch_bumping(&self.shared, upkeep, interval).await
    }

    /// Look at the repository once and tell the hosts that have not confirmed the newest good
    /// commit to converge to it. A failed fetch or an unreadable commit changes nothing that runs.
    /// Then give the devices whose tags differ from that commit the tags it declares, and learn
    /// the name of the tailnet while it is unknown, and read the tailnet's approvals again when
    /// the last reading is old.
    pub async fn tick<Obs: Observe + Sync>(&self, poller: &Obs) {
        self.syncer.poll(&Traced::new(poller)).await;
        self.shared.retag().await;
        self.shared.learn_tailnet().await;
        let _reading = self.shared.approvals().await;
    }

    /// The routes that take webhooks, to be served on a listener of their own, outside the tailnet
    /// check: a request is admitted only with the HMAC-SHA256 of its body under `secret`. A
    /// webhook that names the followed `branch` (or names none) makes [`Hub::run`] look at the
    /// repository now; the answers are listed with [`aegis_api::version_1::WEBHOOKS_PATH`].
    pub fn webhook_routes(&self, secret: Secret, branch: &str) -> Router {
        webhook::routes(Arc::clone(&self.shared), secret, branch)
    }

    /// [`Hub::tick`] every `interval`, or as soon as a webhook asks for it, forever.
    pub async fn run<Obs: Observe + Sync>(&self, poller: &Obs, interval: Duration) -> Infallible {
        forever(self, poller, interval).await
    }
}

/// The client of one agent, ready to be kept under its host name.
struct Ready {
    host: HostName,
    client: ApiClient,
}

/// The clients of every agent, by host name.
struct Clients(BTreeMap<HostName, ApiClient>);

impl FromIterator<Ready> for Clients {
    fn from_iter<Source: IntoIterator<Item = Ready>>(source: Source) -> Self {
        let entries = source.into_iter().map(|ready| (ready.host, ready.client));
        Self(entries.collect())
    }
}

fn client_for(address: &AgentAddress) -> Result<Ready, ClientError> {
    let client = ApiClient::new(address.base.clone())?;
    Ok(Ready {
        host: address.host.clone(),
        client,
    })
}

async fn forever<Obs: Observe + Sync>(hub: &Hub, poller: &Obs, interval: Duration) -> Infallible {
    loop {
        hub.tick(poller).await;
        let wake = hub.shared.memory.wake.notified();
        tokio::select! {
            () = tokio::time::sleep(interval) => {}
            () = wake => {}
        }
    }
}
