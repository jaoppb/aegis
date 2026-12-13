//! The controller's orchestration: look at the repository, pick the hosts to tell, ask each agent
//! to converge and keep what they answer.
//!
//! The use case holds no state and does no IO. The calls to agents, the book of what they answered,
//! the way tasks start and the sink of events are ports; the report an agent returns is opaque to
//! it, so a caller keeps whatever shape it serves operators with.

use std::fmt;
use std::future::Future;
use std::sync::Arc;

use aegis_domain::{CommitSha, HostName, HostNames, StackName};
use futures_util::FutureExt;
use futures_util::future::join_all;

use crate::events::{Event, Events, FailureKind, Quiet, SkipKind, SyncEvent};
use crate::fleet::{Observation, Order, Unsyncable};
use crate::poll::Observe;
use crate::source::Reason;

/// Why a call to an agent gave no report that counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFailure {
    kind: FailureKind,
    reason: Reason,
}

impl CallFailure {
    /// A failure of `kind`, described by `cause`, which must hold no secret nor the agent's
    /// address.
    #[must_use]
    pub fn new(kind: FailureKind, cause: &impl fmt::Display) -> Self {
        Self {
            kind,
            reason: Reason::new(cause),
        }
    }

    /// What kind of failure it was.
    #[must_use]
    pub const fn kind(&self) -> FailureKind {
        self.kind
    }
}

impl fmt::Display for CallFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.reason.fmt(formatter)
    }
}

/// Why a host's sync has no report: the agent was not called, the call failed, or its task died.
/// The caller words each for the operator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setback {
    /// The agent was not called, for this reason.
    Skipped(SkipKind),
    /// The call failed.
    Failed(CallFailure),
    /// The task that made the call died.
    Lost,
}

/// A report that passed the checks, with the host and commit it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmed<Report> {
    host: HostName,
    commit: CommitSha,
    report: Report,
}

impl<Report> Confirmed<Report> {
    /// `report`, which names `host` and `commit`.
    #[must_use]
    pub const fn new(host: HostName, commit: CommitSha, report: Report) -> Self {
        Self {
            host,
            commit,
            report,
        }
    }

    /// The host that reported.
    #[must_use]
    pub const fn host(&self) -> &HostName {
        &self.host
    }

    /// The commit it reported.
    #[must_use]
    pub const fn commit(&self) -> &CommitSha {
        &self.commit
    }

    /// The report.
    #[must_use]
    pub const fn report(&self) -> &Report {
        &self.report
    }
}

/// What a call to an agent came to: a report that counts, or why not.
pub type Answer<Report> = Result<Confirmed<Report>, CallFailure>;

/// What to ask an agent: converge to `commit`, all stacks or only one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconciliation {
    commit: CommitSha,
    stack: Option<StackName>,
}

impl Reconciliation {
    /// Converge every stack to `commit`.
    #[must_use]
    pub const fn new(commit: CommitSha) -> Self {
        Self {
            commit,
            stack: None,
        }
    }

    /// The same request, limited to `stack`.
    #[must_use]
    pub fn only(self, stack: Option<StackName>) -> Self {
        Self { stack, ..self }
    }

    /// The commit to converge to.
    #[must_use]
    pub const fn commit(&self) -> &CommitSha {
        &self.commit
    }

    /// The only stack to converge, when not all of them.
    #[must_use]
    pub const fn stack(&self) -> Option<&StackName> {
        self.stack.as_ref()
    }
}

/// The hosts a sync is for, and the stack it is limited to when it names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    hosts: HostNames,
    stack: Option<StackName>,
}

impl Assignment {
    /// Sync every stack of `hosts`.
    #[must_use]
    pub const fn new(hosts: HostNames) -> Self {
        Self { hosts, stack: None }
    }

    /// The same assignment, limited to `stack` when there is one.
    #[must_use]
    pub fn only(self, stack: Option<StackName>) -> Self {
        Self { stack, ..self }
    }

    fn request(&self, commit: CommitSha) -> Reconciliation {
        Reconciliation::new(commit).only(self.stack.clone())
    }
}

/// How one host's sync ended: the agent's report, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced<Report> {
    host: HostName,
    result: Result<Report, Setback>,
}

impl<Report> Synced<Report> {
    /// The sync of `host` ended as `result` says.
    #[must_use]
    pub const fn new(host: HostName, result: Result<Report, Setback>) -> Self {
        Self { host, result }
    }

    /// The host.
    #[must_use]
    pub const fn host(&self) -> &HostName {
        &self.host
    }

    /// The report of its agent, or why there is none.
    pub const fn result(&self) -> &Result<Report, Setback> {
        &self.result
    }
}

/// The syncs of the hosts that were asked, in the order they were asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedHosts<Report>(Vec<Synced<Report>>);

impl<Report> SyncedHosts<Report> {
    /// The syncs, one per host.
    #[must_use]
    pub const fn new(syncs: Vec<Synced<Report>>) -> Self {
        Self(syncs)
    }

    /// Every sync, in order.
    pub fn iter(&self) -> impl Iterator<Item = &Synced<Report>> {
        self.0.iter()
    }
}

/// Calls the agents.
pub trait AgentCalls {
    /// What an agent reports, as the caller keeps it.
    type Report: Clone + Send + 'static;

    /// Whether the controller has an agent for `host`.
    fn serves(&self, host: &HostName) -> bool;

    /// Ask the agent of `host` to reconcile, and judge the answer: a report about that host that
    /// names a well-formed commit.
    fn reconcile(
        &self,
        host: &HostName,
        request: &Reconciliation,
    ) -> impl Future<Output = Answer<Self::Report>> + Send;

    /// Ask the agent of `host` whether it answers at all, without asking it to do anything.
    fn probe(&self, host: &HostName) -> impl Future<Output = Result<(), CallFailure>> + Send;
}

/// The book of what the controller knows of the fleet, and which hosts are being called.
pub trait Claims {
    /// What an agent reports.
    type Report: Send + 'static;

    /// Take in what a look found, and say whom to tell about the goal.
    fn take_in(&self, observation: Observation) -> Option<Order>;

    /// The commit a sync should bring the hosts to.
    ///
    /// # Errors
    ///
    /// Returns [`Unsyncable`] when there is none.
    fn target(&self) -> Result<CommitSha, Unsyncable>;

    /// Claim `host` for a call, and say whether it was free.
    fn claim(&self, host: &HostName) -> bool;

    /// The call to `host` ended: its report counts, or the failure is kept; either way the host is
    /// free again.
    fn settle(&self, host: &HostName, answer: Answer<Self::Report>);

    /// The call to `host` is over and left nothing to keep: the host is free again.
    fn release(&self, host: &HostName);

    /// The mapped hosts that confirmed the target.
    fn confirmed(&self) -> HostNames;

    /// The agent of `host` did not answer a probe: keep why, forget its confirmation and free it.
    fn lapse(&self, host: &HostName, failure: CallFailure);
}

/// What the runtime lends the use case: tasks of their own, and the one turn to look at the
/// repository.
pub trait Tasks {
    /// Proof that it is this look's turn: no other look fetches or takes in until it is dropped.
    type Turn: Send;

    /// Wait for the turn to look at the repository, so a newer look is never overwritten by an
    /// older one that finished later.
    fn turn(&self) -> impl Future<Output = Self::Turn> + Send;

    /// Start `work` now. The future that comes back gives its result, or `None` when the task
    /// died; dropping it leaves the task running.
    fn start<Work, Output>(&self, work: Work) -> impl Future<Output = Option<Output>> + Send
    where
        Work: Future<Output = Output> + Send + 'static,
        Output: Send + 'static;
}

/// What came of asking an agent to reconcile.
enum Asked<Report> {
    /// The agent was not called, for this reason.
    Skipped(SkipKind),
    /// The agent answered, or the call failed.
    Answered(Answer<Report>),
}

/// Looks at the repository and tells the agents to converge.
#[derive(Debug)]
pub struct Syncer<Calls, Book, Spawner, Recorder = Quiet> {
    calls: Calls,
    claims: Book,
    tasks: Spawner,
    events: Recorder,
}

impl<Calls, Book, Spawner> Syncer<Calls, Book, Spawner> {
    /// A syncer that calls agents through `calls`, keeps its book in `claims` and starts tasks
    /// with `tasks`. What it decides goes unreported until [`Syncer::with_events`].
    #[must_use]
    pub const fn new(calls: Calls, claims: Book, tasks: Spawner) -> Self {
        Self {
            calls,
            claims,
            tasks,
            events: Quiet,
        }
    }
}

impl<Calls, Book, Spawner, Recorder> Syncer<Calls, Book, Spawner, Recorder> {
    /// The same syncer that reports what it decides to `events`.
    #[must_use]
    pub fn with_events<Next: Events>(self, events: Next) -> Syncer<Calls, Book, Spawner, Next> {
        Syncer {
            calls: self.calls,
            claims: self.claims,
            tasks: self.tasks,
            events,
        }
    }
}

impl<Calls, Book, Spawner, Recorder> Syncer<Calls, Book, Spawner, Recorder>
where
    Calls: AgentCalls + Send + Sync + 'static,
    Book: Claims<Report = Calls::Report> + Send + Sync + 'static,
    Spawner: Tasks + Send + Sync + 'static,
    Recorder: Events + Send + Sync + 'static,
{
    /// Look at the repository, never at the same time as another look, and say whom to tell about
    /// the goal it found.
    pub async fn look<Obs: Observe + Sync>(&self, observer: &Obs) -> Option<Order> {
        let _turn = self.tasks.turn().await;
        let observation = observer.observe().await;
        self.claims.take_in(observation)
    }

    /// Look at the repository once and start telling the hosts that have not confirmed the goal to
    /// converge. Each call runs in a task of its own, so a slow deploy on one host delays neither
    /// the others nor the next poll.
    pub async fn poll<Obs: Observe + Sync>(self: &Arc<Self>, observer: &Obs) {
        let order = self.look(observer).await;
        let due = order.iter();
        due.for_each(|each| self.tell(each));
        let watched = self.claims.confirmed();
        watched.iter().for_each(|host| self.watch(host));
    }

    fn watch(self: &Arc<Self>, host: &HostName) {
        let call = Self::probe_call(Arc::clone(self), host.clone());
        drop(self.tasks.start(call));
    }

    async fn probe_call(this: Arc<Self>, host: HostName) {
        let outcome = this.probe_unless_refused(&host).await;
        this.probed(&host, outcome);
    }

    async fn probe_unless_refused(&self, host: &HostName) -> Option<Result<(), CallFailure>> {
        match self.refusal(host) {
            Some(_) => None,
            None => Some(self.calls.probe(host).await),
        }
    }

    fn probed(&self, host: &HostName, outcome: Option<Result<(), CallFailure>>) {
        match outcome {
            None => (),
            Some(Ok(())) => self.claims.release(host),
            Some(Err(failure)) => self.lapsed(host, failure),
        }
    }

    fn lapsed(&self, host: &HostName, failure: CallFailure) {
        let event = SyncEvent::Failed {
            host: host.clone(),
            kind: failure.kind(),
        };
        self.events.record(&Event::Sync(event));
        self.claims.lapse(host, failure);
    }

    /// Look at the repository now, then make the hosts of `assignment` converge at the same time
    /// and collect the answers in the order of the hosts.
    ///
    /// # Errors
    ///
    /// Returns [`Unsyncable`] when the remote cannot be fetched, the newest commit cannot be read
    /// or no commit has loaded: there is no commit to sync to.
    pub async fn sync<Obs: Observe + Sync>(
        self: &Arc<Self>,
        observer: &Obs,
        assignment: &Assignment,
    ) -> Result<SyncedHosts<Calls::Report>, Unsyncable> {
        drop(self.look(observer).await);
        let request = assignment.request(self.claims.target()?);
        let hosts = assignment.hosts.iter();
        let started: Vec<_> = hosts.map(|host| self.start(host, &request)).collect();
        Ok(SyncedHosts::new(join_all(started).await))
    }

    fn tell(self: &Arc<Self>, order: &Order) {
        let hosts = order.hosts().iter();
        hosts.for_each(|host| self.launch(host, order.commit()));
    }

    fn launch(self: &Arc<Self>, host: &HostName, commit: &CommitSha) {
        let request = Reconciliation::new(commit.clone());
        let call = Self::poll_call(Arc::clone(self), host.clone(), request);
        drop(self.tasks.start(call));
    }

    async fn poll_call(this: Arc<Self>, host: HostName, request: Reconciliation) {
        match this.ask(&host, &request).await {
            Asked::Answered(answer) => this.claims.settle(&host, answer),
            Asked::Skipped(_) => (),
        }
    }

    fn start(
        self: &Arc<Self>,
        host: &HostName,
        request: &Reconciliation,
    ) -> impl Future<Output = Synced<Calls::Report>> + Send {
        let call = Self::sync_call(Arc::clone(self), host.clone(), request.clone());
        let named = host.clone();
        self.tasks
            .start(call)
            .map(move |done| Synced::new(named, done.unwrap_or_else(|| Err(Setback::Lost))))
    }

    async fn sync_call(
        this: Arc<Self>,
        host: HostName,
        request: Reconciliation,
    ) -> Result<Calls::Report, Setback> {
        this.converge(&host, &request).await
    }

    /// Ask the agent of `host` to converge, and say how it went. A whole-host sync is recorded
    /// like a reconcile of the poll; a sync of one stack only frees the host, because its report
    /// does not stand for the host.
    async fn converge(
        &self,
        host: &HostName,
        request: &Reconciliation,
    ) -> Result<Calls::Report, Setback> {
        let answer = match self.ask(host, request).await {
            Asked::Skipped(kind) => return Err(Setback::Skipped(kind)),
            Asked::Answered(answer) => answer,
        };
        let summary = answer
            .as_ref()
            .map(|confirmed| confirmed.report().clone())
            .map_err(|failure| Setback::Failed(failure.clone()));
        let recorded = request.stack().is_none().then_some(answer);
        self.conclude(host, recorded);
        summary
    }

    fn conclude(&self, host: &HostName, recorded: Option<Answer<Calls::Report>>) {
        match recorded {
            Some(answer) => self.claims.settle(host, answer),
            None => self.claims.release(host),
        }
    }

    /// Ask the agent of `host` to reconcile `request`, unless the host has no agent or a call to
    /// it is already running. The host stays claimed until the caller settles or releases it.
    async fn ask(&self, host: &HostName, request: &Reconciliation) -> Asked<Calls::Report> {
        match self.refusal(host) {
            Some(kind) => self.skipped(host, kind),
            None => self.call(host, request).await,
        }
    }

    /// Why the agent of `host` must not be called now, when it must not. Claims the host when it
    /// may be called.
    fn refusal(&self, host: &HostName) -> Option<SkipKind> {
        let unserved = (!self.calls.serves(host)).then_some(SkipKind::NoAgent);
        unserved.or_else(|| (!self.claims.claim(host)).then_some(SkipKind::Running))
    }

    async fn call(&self, host: &HostName, request: &Reconciliation) -> Asked<Calls::Report> {
        let answer = self.calls.reconcile(host, request).await;
        let host = host.clone();
        let event = match &answer {
            Ok(_) => SyncEvent::Recorded { host },
            Err(failure) => SyncEvent::Failed {
                host,
                kind: failure.kind(),
            },
        };
        self.events.record(&Event::Sync(event));
        Asked::Answered(answer)
    }

    fn skipped(&self, host: &HostName, kind: SkipKind) -> Asked<Calls::Report> {
        let host = host.clone();
        self.events
            .record(&Event::Sync(SyncEvent::Skipped { host, kind }));
        Asked::Skipped(kind)
    }
}
