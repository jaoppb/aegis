//! The sync use case through fakes of the agents, the book, the tasks and the events.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use aegis_application::{
    AgentCalls, Answer, Assignment, CallFailure, Claims, Confirmed, Event, Events, FailureKind,
    Fleet, Goal, Observation, Observe, Order, Outcome, Reason, Reconciliation, Setback, SkipKind,
    SyncEvent, Syncer, Tasks, Unsyncable,
};
use aegis_domain::{CommitSha, HostName, HostNames, StackName};
use futures_util::FutureExt;

#[cfg(test)]
fn host(name: &str) -> HostName {
    HostName::new(name).unwrap()
}

#[cfg(test)]
fn commit() -> CommitSha {
    CommitSha::new("abc1234").unwrap()
}

/// Agents that answer a fixed report, or fail, by host.
#[cfg(test)]
struct Agents {
    served: BTreeSet<HostName>,
    broken: BTreeSet<HostName>,
    silent: BTreeSet<HostName>,
    probed: Arc<Mutex<Vec<HostName>>>,
    asked: Mutex<Vec<Reconciliation>>,
}

#[cfg(test)]
impl Agents {
    fn serving(names: &[&str]) -> Self {
        Self {
            served: names.iter().map(|name| host(name)).collect(),
            broken: BTreeSet::new(),
            silent: BTreeSet::new(),
            probed: Arc::default(),
            asked: Mutex::new(Vec::new()),
        }
    }

    /// The agent of `name` answers reconciles but not probes.
    fn silencing(mut self, name: &str) -> Self {
        self.silent.insert(host(name));
        self
    }

    fn breaking(mut self, name: &str) -> Self {
        self.broken.insert(host(name));
        self
    }
}

#[cfg(test)]
impl AgentCalls for Agents {
    type Report = String;

    fn serves(&self, host: &HostName) -> bool {
        self.served.contains(host)
    }

    fn reconcile(
        &self,
        host: &HostName,
        request: &Reconciliation,
    ) -> impl Future<Output = Answer<String>> + Send {
        self.asked.lock().unwrap().push(request.clone());
        let report = format!("report of {host}");
        let confirmed = Confirmed::new(host.clone(), request.commit().clone(), report);
        let broken = self.broken.contains(host);
        let failure =
            broken.then(|| CallFailure::new(FailureKind::Unreachable, &"the agent is unreachable"));
        std::future::ready(failure.map_or(Ok(confirmed), Err))
    }

    fn probe(&self, host: &HostName) -> impl Future<Output = Result<(), CallFailure>> + Send {
        self.probed.lock().unwrap().push(host.clone());
        let down = self.silent.contains(host);
        let failure = down.then(|| CallFailure::new(FailureKind::Timeout, &"the agent timed out"));
        std::future::ready(failure.map_or(Ok(()), Err))
    }
}

/// What the book was told.
#[cfg(test)]
#[derive(Default)]
struct Told {
    settled: BTreeMap<HostName, Result<String, String>>,
    released: Vec<HostName>,
    taken: Vec<CommitSha>,
    flying: BTreeSet<HostName>,
    lapsed: BTreeMap<HostName, String>,
}

#[cfg(test)]
struct Book {
    fleet: Mutex<Fleet>,
    mapped: HostNames,
    told: Mutex<Told>,
}

/// The book, shared with the test.
#[cfg(test)]
struct Shelf(Arc<Book>);

#[cfg(test)]
impl Book {
    fn mapping(names: &[&str]) -> Self {
        Self {
            fleet: Mutex::new(Fleet::default()),
            mapped: names.iter().map(|name| host(name)).collect(),
            told: Mutex::new(Told::default()),
        }
    }

    /// Remember the commit a look found, in the order the looks were taken in.
    fn take(&self, observation: &Observation) {
        let found = match observation {
            Observation::Loaded(goal) => Some(goal.commit().clone()),
            _ => None,
        };
        self.told.lock().unwrap().taken.extend(found);
    }

    fn confirm(&self, answer: &Answer<String>) {
        let mut fleet = self.fleet.lock().unwrap();
        let confirmed = answer.iter();
        confirmed.for_each(|each| fleet.acknowledge(each.host(), each.commit()));
    }

    fn busy(self, name: &str) -> Self {
        self.told.lock().unwrap().flying.insert(host(name));
        self
    }
}

#[cfg(test)]
impl Claims for Shelf {
    type Report = String;

    fn take_in(&self, observation: Observation) -> Option<Order> {
        self.0.take(&observation);
        let mut fleet = self.0.fleet.lock().unwrap();
        fleet.observe(observation);
        fleet.order(&self.0.mapped)
    }

    fn target(&self) -> Result<CommitSha, Unsyncable> {
        let fleet = self.0.fleet.lock().unwrap_or_else(PoisonError::into_inner);
        fleet.target()
    }

    fn claim(&self, host: &HostName) -> bool {
        self.0.told.lock().unwrap().flying.insert(host.clone())
    }

    fn settle(&self, host: &HostName, answer: Answer<String>) {
        let mut told = self.0.told.lock().unwrap();
        told.flying.remove(host);
        self.0.confirm(&answer);
        let kept = answer
            .map(|confirmed| confirmed.report().clone())
            .map_err(|failure| failure.to_string());
        told.settled.insert(host.clone(), kept);
    }

    fn release(&self, host: &HostName) {
        let mut told = self.0.told.lock().unwrap();
        told.flying.remove(host);
        told.released.push(host.clone());
    }

    fn confirmed(&self) -> HostNames {
        let fleet = self.0.fleet.lock().unwrap();
        fleet.confirmed_among(&self.0.mapped)
    }

    fn lapse(&self, host: &HostName, failure: CallFailure) {
        self.0.fleet.lock().unwrap().lapse(host);
        let mut told = self.0.told.lock().unwrap();
        told.flying.remove(host);
        told.lapsed.insert(host.clone(), failure.to_string());
    }
}

/// Starts work on the test runtime.
#[cfg(test)]
#[derive(Default)]
struct Spawn {
    turn: Arc<tokio::sync::Mutex<()>>,
}

#[cfg(test)]
impl Tasks for Spawn {
    type Turn = tokio::sync::OwnedMutexGuard<()>;

    fn turn(&self) -> impl Future<Output = Self::Turn> + Send {
        Arc::clone(&self.turn).lock_owned()
    }

    fn start<Work, Output>(&self, work: Work) -> impl Future<Output = Option<Output>> + Send
    where
        Work: Future<Output = Output> + Send + 'static,
        Output: Send + 'static,
    {
        tokio::spawn(work).map(Result::ok)
    }
}

/// Writes what it hears into `Heard`.
#[cfg(test)]
struct Ear(Arc<Heard>);

#[cfg(test)]
#[derive(Default)]
struct Heard(Mutex<Vec<Event>>);

#[cfg(test)]
impl Events for Ear {
    fn record(&self, event: &Event) {
        self.0.0.lock().unwrap().push(event.clone());
    }
}

/// A repository that always looks the same.
#[cfg(test)]
struct Repository(Observation);

#[cfg(test)]
impl Observe for Repository {
    fn observe(&self) -> impl Future<Output = Observation> + Send {
        std::future::ready(self.0.clone())
    }
}

#[cfg(test)]
fn loaded() -> Repository {
    Repository(Observation::Loaded(Goal::new(commit(), Outcome::default())))
}

#[cfg(test)]
type Wired = Arc<Syncer<Agents, Shelf, Spawn, Ear>>;

#[cfg(test)]
fn wired(agents: Agents, book: &Arc<Book>, heard: &Arc<Heard>) -> Wired {
    let syncer = Syncer::new(agents, Shelf(Arc::clone(book)), Spawn::default());
    Arc::new(syncer.with_events(Ear(Arc::clone(heard))))
}

/// A repository whose first look is slow and whose later looks are quick, each finding a commit
/// of its own.
#[cfg(test)]
#[derive(Default)]
struct Sequence(AtomicUsize);

#[cfg(test)]
async fn found_after(delay: usize) -> Observation {
    for _ in 0..delay {
        tokio::task::yield_now().await;
    }
    let commit = CommitSha::new(format!("abc123{delay}")).unwrap();
    Observation::Loaded(Goal::new(commit, Outcome::default()))
}

#[cfg(test)]
impl Observe for Sequence {
    fn observe(&self) -> impl Future<Output = Observation> + Send {
        let number = self.0.fetch_add(1, Ordering::SeqCst);
        let delay = [20, 0].get(number).copied().unwrap_or_default();
        found_after(delay)
    }
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
async fn settle_tasks() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[cfg(test)]
fn everyone(names: &[&str]) -> Assignment {
    Assignment::new(names.iter().map(|name| host(name)).collect())
}

#[cfg(test)]
async fn a_poll_tells_every_unconfirmed_host_and_records_what_they_answer_case() {
    let book = Arc::new(Book::mapping(&["alpha", "beta"]));
    let heard = Arc::new(Heard::default());
    let syncer = wired(Agents::serving(&["alpha", "beta"]), &book, &heard);
    syncer.poll(&loaded()).await;
    settle_tasks().await;
    let told = book.told.lock().unwrap();
    assert_eq!(told.settled.len(), 2);
    assert_eq!(
        told.settled[&host("alpha")],
        Ok("report of alpha".to_owned())
    );
    assert!(told.flying.is_empty());
    drop(told);
    let recorded = SyncEvent::Recorded { host: host("beta") };
    assert!(heard.0.lock().unwrap().contains(&Event::Sync(recorded)));
}

#[cfg(test)]
async fn a_poll_skips_a_host_without_an_agent_and_says_so_case() {
    let book = Arc::new(Book::mapping(&["alpha", "beta"]));
    let heard = Arc::new(Heard::default());
    let syncer = wired(Agents::serving(&["alpha"]), &book, &heard);
    syncer.poll(&loaded()).await;
    settle_tasks().await;
    assert!(
        !book
            .told
            .lock()
            .unwrap()
            .settled
            .contains_key(&host("beta"))
    );
    let skipped = SyncEvent::Skipped {
        host: host("beta"),
        kind: SkipKind::NoAgent,
    };
    assert!(heard.0.lock().unwrap().contains(&Event::Sync(skipped)));
}

#[cfg(test)]
async fn a_poll_leaves_a_host_alone_while_a_call_to_it_is_running_case() {
    let book = Arc::new(Book::mapping(&["alpha"]).busy("alpha"));
    let heard = Arc::new(Heard::default());
    let syncer = wired(Agents::serving(&["alpha"]), &book, &heard);
    syncer.poll(&loaded()).await;
    settle_tasks().await;
    assert!(book.told.lock().unwrap().settled.is_empty());
    let skipped = SyncEvent::Skipped {
        host: host("alpha"),
        kind: SkipKind::Running,
    };
    assert!(heard.0.lock().unwrap().contains(&Event::Sync(skipped)));
}

#[cfg(test)]
async fn a_failed_call_is_kept_with_its_reason_and_reported_case() {
    let book = Arc::new(Book::mapping(&["alpha"]));
    let heard = Arc::new(Heard::default());
    let syncer = wired(Agents::serving(&["alpha"]).breaking("alpha"), &book, &heard);
    syncer.poll(&loaded()).await;
    settle_tasks().await;
    let kept = book.told.lock().unwrap().settled[&host("alpha")].clone();
    assert_eq!(kept, Err("the agent is unreachable".to_owned()));
    let failed = SyncEvent::Failed {
        host: host("alpha"),
        kind: FailureKind::Unreachable,
    };
    assert!(heard.0.lock().unwrap().contains(&Event::Sync(failed)));
}

#[cfg(test)]
async fn a_poll_that_finds_nothing_to_tell_calls_no_agent_case() {
    let book = Arc::new(Book::mapping(&["alpha"]));
    let heard = Arc::new(Heard::default());
    let unreachable = Repository(Observation::Unreachable(Reason::new(&"down")));
    let syncer = wired(Agents::serving(&["alpha"]), &book, &heard);
    syncer.poll(&unreachable).await;
    settle_tasks().await;
    assert!(book.told.lock().unwrap().settled.is_empty());
}

#[cfg(test)]
async fn a_sync_answers_every_host_in_the_order_it_was_given_case() {
    let book = Arc::new(Book::mapping(&["alpha", "beta"]));
    let heard = Arc::new(Heard::default());
    let syncer = wired(
        Agents::serving(&["alpha", "beta"]).breaking("beta"),
        &book,
        &heard,
    );
    let answers = syncer
        .sync(&loaded(), &everyone(&["beta", "alpha"]))
        .await
        .unwrap();
    let outcomes: Vec<_> = answers
        .iter()
        .map(|each| (each.host().as_str().to_owned(), each.result().clone()))
        .collect();
    assert_eq!(outcomes[0].0, "beta");
    let unreachable = CallFailure::new(FailureKind::Unreachable, &"the agent is unreachable");
    assert_eq!(outcomes[0].1, Err(Setback::Failed(unreachable)));
    assert_eq!(outcomes[1].1.as_ref().unwrap(), "report of alpha");
    assert_eq!(book.told.lock().unwrap().settled.len(), 2);
}

#[cfg(test)]
async fn a_sync_of_one_stack_frees_the_host_and_records_nothing_case() {
    let book = Arc::new(Book::mapping(&["alpha"]));
    let heard = Arc::new(Heard::default());
    let syncer = wired(Agents::serving(&["alpha"]), &book, &heard);
    let only = everyone(&["alpha"]).only(Some(StackName::new("web").unwrap()));
    let answers = syncer.sync(&loaded(), &only).await.unwrap();
    assert!(answers.iter().all(|each| each.result().is_ok()));
    let told = book.told.lock().unwrap();
    assert!(told.settled.is_empty());
    assert_eq!(told.released, vec![host("alpha")]);
}

#[cfg(test)]
async fn a_sync_names_the_busy_host_as_failed_without_calling_it_case() {
    let book = Arc::new(Book::mapping(&["alpha"]).busy("alpha"));
    let heard = Arc::new(Heard::default());
    let syncer = wired(Agents::serving(&["alpha"]), &book, &heard);
    let answers = syncer.sync(&loaded(), &everyone(&["alpha"])).await.unwrap();
    let failure = answers.iter().next().unwrap().result().clone().unwrap_err();
    assert_eq!(failure, Setback::Skipped(SkipKind::Running));
}

#[cfg(test)]
async fn a_sync_without_a_reachable_remote_has_no_commit_to_sync_to_case() {
    let book = Arc::new(Book::mapping(&["alpha"]));
    let heard = Arc::new(Heard::default());
    let syncer = wired(Agents::serving(&["alpha"]), &book, &heard);
    let unreachable = Repository(Observation::Unreachable(Reason::new(&"down")));
    let refused = syncer.sync(&unreachable, &everyone(&["alpha"])).await;
    assert_eq!(refused.unwrap_err().to_string(), "down");
}

#[cfg(test)]
fn probes(agents: &Agents) -> Arc<Mutex<Vec<HostName>>> {
    Arc::clone(&agents.probed)
}

#[cfg(test)]
fn sorted(probed: &Mutex<Vec<HostName>>) -> Vec<HostName> {
    let mut found = probed.lock().unwrap().clone();
    found.sort();
    found
}

#[cfg(test)]
fn assert_lapsed_beta(book: &Book) {
    let told = book.told.lock().unwrap();
    assert_eq!(told.lapsed.len(), 1);
    assert_eq!(told.lapsed[&host("beta")], "the agent timed out");
    assert_eq!(told.flying.len(), 0);
}

#[cfg(test)]
async fn a_later_poll_probes_the_confirmed_hosts_and_lapses_the_silent_one_case() {
    let book = Arc::new(Book::mapping(&["alpha", "beta"]));
    let heard = Arc::new(Heard::default());
    let agents = Agents::serving(&["alpha", "beta"]).silencing("beta");
    let probed = probes(&agents);
    let syncer = wired(agents, &book, &heard);
    syncer.poll(&loaded()).await;
    settle_tasks().await;
    assert_eq!(sorted(&probed).len(), 0);
    syncer.poll(&loaded()).await;
    settle_tasks().await;
    assert_eq!(sorted(&probed), vec![host("alpha"), host("beta")]);
    assert_lapsed_beta(&book);
    let confirmed = book.fleet.lock().unwrap().confirmed_among(&book.mapped);
    assert_eq!(confirmed, HostNames::from_iter([host("alpha")]));
}

#[cfg(test)]
async fn a_probe_leaves_a_host_alone_while_a_call_to_it_is_running_case() {
    let book = Arc::new(Book::mapping(&["alpha", "beta"]));
    let heard = Arc::new(Heard::default());
    let agents = Agents::serving(&["alpha", "beta"]);
    let probed = probes(&agents);
    let syncer = wired(agents, &book, &heard);
    syncer.poll(&loaded()).await;
    settle_tasks().await;
    book.told.lock().unwrap().flying.insert(host("alpha"));
    syncer.poll(&loaded()).await;
    settle_tasks().await;
    assert_eq!(sorted(&probed), vec![host("beta")]);
}

#[test]
fn a_later_poll_probes_the_confirmed_hosts_and_lapses_the_silent_one() {
    block_on(a_later_poll_probes_the_confirmed_hosts_and_lapses_the_silent_one_case());
}

#[test]
fn a_probe_leaves_a_host_alone_while_a_call_to_it_is_running() {
    block_on(a_probe_leaves_a_host_alone_while_a_call_to_it_is_running_case());
}

#[test]
fn a_poll_tells_every_unconfirmed_host_and_records_what_they_answer() {
    block_on(a_poll_tells_every_unconfirmed_host_and_records_what_they_answer_case());
}

#[test]
fn a_poll_skips_a_host_without_an_agent_and_says_so() {
    block_on(a_poll_skips_a_host_without_an_agent_and_says_so_case());
}

#[test]
fn a_poll_leaves_a_host_alone_while_a_call_to_it_is_running() {
    block_on(a_poll_leaves_a_host_alone_while_a_call_to_it_is_running_case());
}

#[test]
fn a_failed_call_is_kept_with_its_reason_and_reported() {
    block_on(a_failed_call_is_kept_with_its_reason_and_reported_case());
}

#[test]
fn a_poll_that_finds_nothing_to_tell_calls_no_agent() {
    block_on(a_poll_that_finds_nothing_to_tell_calls_no_agent_case());
}

#[test]
fn a_sync_answers_every_host_in_the_order_it_was_given() {
    block_on(a_sync_answers_every_host_in_the_order_it_was_given_case());
}

#[test]
fn a_sync_of_one_stack_frees_the_host_and_records_nothing() {
    block_on(a_sync_of_one_stack_frees_the_host_and_records_nothing_case());
}

#[test]
fn a_sync_names_the_busy_host_as_failed_without_calling_it() {
    block_on(a_sync_names_the_busy_host_as_failed_without_calling_it_case());
}

#[test]
fn a_sync_without_a_reachable_remote_has_no_commit_to_sync_to() {
    block_on(a_sync_without_a_reachable_remote_has_no_commit_to_sync_to_case());
}

#[cfg(test)]
async fn two_looks_at_once_are_taken_in_the_order_they_fetched_case() {
    let book = Arc::new(Book::mapping(&["alpha"]));
    let heard = Arc::new(Heard::default());
    let syncer = wired(Agents::serving(&["alpha"]), &book, &heard);
    let repository = Sequence::default();
    let slow = syncer.look(&repository);
    let quick = syncer.look(&repository);
    futures_util::future::join(slow, quick).await;
    let taken = book.told.lock().unwrap().taken.clone();
    let commits: Vec<_> = taken.iter().map(CommitSha::as_str).collect();
    assert_eq!(commits, vec!["abc12320", "abc1230"]);
}

#[test]
fn two_looks_at_once_are_taken_in_the_order_they_fetched() {
    block_on(two_looks_at_once_are_taken_in_the_order_they_fetched_case());
}
