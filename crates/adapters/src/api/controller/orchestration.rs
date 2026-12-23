//! The adapters of the sync use case: the agents' HTTP clients as [`AgentCalls`], the controller's
//! book as [`Claims`] and `tokio` tasks as [`Tasks`].

use std::future::Future;
use std::sync::Arc;

use aegis_api::version_1::{ReconcileRequest, StatusReport};
use aegis_application::{
    AgentCalls, Answer, CallFailure, Claims, FailureKind, Observation, Observe, Order,
    Reconciliation, Syncer, Tasks, Unsyncable,
};
use aegis_domain::{CommitSha, HostName, HostNames};
use futures_util::FutureExt;
use tokio::sync::OwnedMutexGuard;
use tracing::Instrument;

use super::{FleetPart, Shared, describe, history, kind_of};
use crate::logging::Tracing;

/// The sync use case, wired to the controller's state.
pub(super) type Orchestrator = Syncer<Agents, Ledger, TokioTasks, Tracing>;

/// The use case over the state `shared`.
pub(super) fn orchestrator(shared: &Arc<Shared>) -> Orchestrator {
    let agents = Agents(Arc::clone(shared));
    let ledger = Ledger(Arc::clone(shared));
    Syncer::new(agents, ledger, TokioTasks::default()).with_events(Tracing)
}

/// The agents the controller can reach.
pub(super) struct Agents(Arc<Shared>);

impl AgentCalls for Agents {
    type Report = StatusReport;

    fn serves(&self, host: &HostName) -> bool {
        self.0.agents.contains_key(host)
    }

    async fn reconcile(&self, host: &HostName, request: &Reconciliation) -> Answer<StatusReport> {
        let unknown = || CallFailure::new(FailureKind::Other, &"the host has no agent");
        let client = self.0.agents.get(host).ok_or_else(unknown)?;
        let wire = wire_request(request);
        let span = tracing::info_span!("converge", %host, commit = request.commit().as_str());
        let answer = client.reconcile(&wire).instrument(span).await;
        self.0.judge(host, answer)
    }

    async fn probe(&self, host: &HostName) -> Result<(), CallFailure> {
        let unknown = || CallFailure::new(FailureKind::Other, &"the host has no agent");
        let client = self.0.agents.get(host).ok_or_else(unknown)?;
        let span = tracing::info_span!("probe", %host);
        let answer = client.health().instrument(span).await;
        answer
            .map(drop)
            .map_err(|error| CallFailure::new(kind_of(&error), &describe(&error)))
    }
}

fn wire_request(request: &Reconciliation) -> ReconcileRequest {
    let wire = ReconcileRequest::new(request.commit().as_str());
    match request.stack() {
        Some(stack) => wire.only(stack.as_str()),
        None => wire,
    }
}

/// The book of the controller.
pub(super) struct Ledger(Arc<Shared>);

impl Claims for Ledger {
    type Report = StatusReport;

    fn take_in(&self, observation: Observation) -> Option<Order> {
        let mapped = self.0.mapped();
        let mut book = self.0.book();
        let before = book.fleet.clone();
        book.fleet.observe(observation);
        let changed = book.fleet != before;
        let order = book.fleet.order(&mapped);
        drop(book);
        self.0
            .changes
            .announce(changed.then_some(FleetPart::Target));
        order
    }

    fn target(&self) -> Result<CommitSha, Unsyncable> {
        self.0.book().fleet.target()
    }

    fn claim(&self, host: &HostName) -> bool {
        self.0.book().flying.insert(host.clone())
    }

    fn settle(&self, host: &HostName, answer: Answer<StatusReport>) {
        let entries = history::entries_of(host, &answer, history::now());
        let changed = self.0.book().settle(host, answer);
        let part = changed.then(|| FleetPart::Host(host.clone()));
        self.0.changes.announce(part);
        self.0.remember(entries);
    }

    fn release(&self, host: &HostName) {
        self.0.book().release(host);
    }

    fn confirmed(&self) -> HostNames {
        let mapped = self.0.mapped();
        self.0.book().fleet.confirmed_among(&mapped)
    }

    fn lapse(&self, host: &HostName, failure: CallFailure) {
        let changed = self.0.book().lapse(host, &failure);
        let part = changed.then(|| FleetPart::Host(host.clone()));
        self.0.changes.announce(part);
    }
}

/// Starts work on the `tokio` runtime, and hands out the turn to look at the repository.
#[derive(Debug, Clone, Default)]
pub(super) struct TokioTasks {
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl Tasks for TokioTasks {
    type Turn = OwnedMutexGuard<()>;

    fn turn(&self) -> impl Future<Output = Self::Turn> + Send {
        Arc::clone(&self.turn).lock_owned()
    }

    fn start<Work, Output>(&self, work: Work) -> impl Future<Output = Option<Output>> + Send
    where
        Work: Future<Output = Output> + Send + 'static,
        Output: Send + 'static,
    {
        let handle = tokio::spawn(work.instrument(tracing::Span::current()));
        handle.map(Result::ok)
    }
}

/// A look at the repository inside a `look` span.
pub(super) struct Traced<'poller, Obs>(&'poller Obs);

impl<'poller, Obs> Traced<'poller, Obs> {
    /// `poller`, whose looks are traced.
    pub(super) const fn new(poller: &'poller Obs) -> Self {
        Self(poller)
    }
}

impl<Obs: Observe + Sync> Observe for Traced<'_, Obs> {
    fn observe(&self) -> impl Future<Output = Observation> + Send {
        self.0.observe().instrument(tracing::info_span!("look"))
    }
}
