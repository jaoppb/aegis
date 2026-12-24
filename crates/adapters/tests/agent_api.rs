//! `POST /v1/reconciliations` on a real socket: admission, validation of the body, the answer and the
//! report sent to the controller.

#[path = "refused/mod.rs"]
pub mod refused;

use std::future::{Future, ready};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_adapters::BaseUrl;
use aegis_adapters::api::{
    ApiClient, ClientError, StartUp, reconcile_at_start, reconcile_routes, serve_agent,
};
use aegis_api::version_1::{
    HOST_STATUS_PATH, ProblemKind, ReconcileRequest, StackState, StatusReport,
};
use aegis_application::{
    GitError, PeerAddress, Reason, Reconcile, ReconcileError, WhoIs, WhoIsError,
};
use aegis_domain::{
    CommitSha, Deployment, Detail, HostName, Origin, PeerIdentity, RepoPath, Report, StackName,
    StackReport, TailnetTag, TailnetTags,
};
use axum::extract::State;
use axum::routing::put;
use axum::{Json, Router};
use reqwest::StatusCode;
use tokio::net::TcpListener;

#[cfg(test)]
struct Who(Option<&'static str>);

#[cfg(test)]
impl WhoIs for Who {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        let tags = self.0.map(|name| TailnetTag::new(name).unwrap());
        ready(Ok(PeerIdentity::new(
            tags.into_iter().collect::<TailnetTags>(),
        )))
    }
}

#[cfg(test)]
struct Fixed {
    runs: Arc<Mutex<Vec<String>>>,
    failure: Option<&'static str>,
}

#[cfg(test)]
fn success(commit: CommitSha) -> Report {
    let stack = StackReport::new(RepoPath::new("hosts/h/web").unwrap(), Deployment::Running);
    let origin = Origin::new(HostName::new("h").unwrap(), commit);
    Report::new(origin, std::iter::once(stack).collect())
}

#[cfg(test)]
impl Reconcile for Fixed {
    fn reconcile(
        &self,
        commit: CommitSha,
    ) -> impl Future<Output = Result<Report, ReconcileError>> + Send {
        self.runs.lock().unwrap().push(commit.to_string());
        let failed = |text: &str| Err(ReconcileError::Checkout(GitError::new(Reason::new(&text))));
        ready(self.failure.map_or_else(|| Ok(success(commit)), failed))
    }

    fn reconcile_only(
        &self,
        commit: CommitSha,
        stack: StackName,
    ) -> impl Future<Output = Result<Report, ReconcileError>> + Send {
        self.runs.lock().unwrap().push(format!("{commit}:{stack}"));
        ready(Ok(success(commit)))
    }
}

#[cfg(test)]
async fn controller() -> (BaseUrl, Arc<Mutex<Vec<StatusReport>>>) {
    let received = Arc::new(Mutex::new(Vec::new()));
    let handler = |State(seen): State<Arc<Mutex<Vec<StatusReport>>>>, Json(report)| {
        seen.lock().unwrap().push(report);
        ready(StatusCode::ACCEPTED)
    };
    let app = Router::new()
        .route(HOST_STATUS_PATH, put(handler))
        .with_state(received.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = BaseUrl::new(format!("http://{}", listener.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(listener, app).await });
    (base, received)
}

#[cfg(test)]
struct Running {
    client: ApiClient,
    base: String,
    runs: Arc<Mutex<Vec<String>>>,
    reports: Arc<Mutex<Vec<StatusReport>>>,
}

#[cfg(test)]
async fn agent(caller: Option<&'static str>) -> Running {
    let (controller_url, reports) = controller().await;
    let (client, runs, base) = agent_for(caller, None, controller_url).await;
    Running {
        client,
        base,
        runs,
        reports,
    }
}

/// An agent whose reconciler fails with `failure` when set, reporting to `controller_url`.
#[cfg(test)]
async fn agent_for(
    caller: Option<&'static str>,
    failure: Option<&'static str>,
    controller_url: BaseUrl,
) -> (ApiClient, Arc<Mutex<Vec<String>>>, String) {
    let runs = Arc::new(Mutex::new(Vec::new()));
    let fixed = Fixed {
        runs: runs.clone(),
        failure,
    };
    let routes = reconcile_routes(fixed, ApiClient::new(controller_url).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve_agent(listener, Who(caller), routes));
    (ApiClient::new(BaseUrl::new(&root)).unwrap(), runs, root)
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn the_controller_gets_the_report_and_so_does_the_caller() {
    runtime().block_on(async {
        let running = agent(Some("tag:aegis-controller")).await;
        let answer = running
            .client
            .reconcile(&ReconcileRequest::new("abc1234"))
            .await
            .unwrap();
        assert_eq!(answer.commit(), "abc1234");
        assert_eq!(answer.stacks()[0].state(), StackState::Running);
        assert_eq!(*running.runs.lock().unwrap(), ["abc1234"]);
        assert_eq!(*running.reports.lock().unwrap(), [answer]);
    });
}

#[test]
fn a_started_agent_reconciles_the_checkout_commit_and_reports_it() {
    runtime().block_on(async {
        let (base, reports) = controller().await;
        let runs = Arc::new(Mutex::new(Vec::new()));
        let fixed = Fixed {
            runs: runs.clone(),
            failure: None,
        };
        let commit = CommitSha::new("abc1234").unwrap();
        reconcile_at_start(
            fixed,
            ApiClient::new(base).unwrap(),
            StartUp::pinned(commit),
        )
        .await;
        assert_eq!(*runs.lock().unwrap(), ["abc1234"]);
        assert_eq!(reports.lock().unwrap()[0].commit(), "abc1234");
    });
}

#[test]
fn a_request_for_one_stack_reconciles_it_alone_and_reports_nothing_to_the_controller() {
    runtime().block_on(async {
        let running = agent(Some("tag:aegis-controller")).await;
        let request = ReconcileRequest::new("abc1234").only("web");
        let answer = running.client.reconcile(&request).await.unwrap();
        assert_eq!(answer.commit(), "abc1234");
        assert_eq!(*running.runs.lock().unwrap(), ["abc1234:web"]);
        assert!(running.reports.lock().unwrap().is_empty());
    });
}

#[test]
fn a_stack_name_that_is_not_a_name_is_refused_before_anything_runs() {
    runtime().block_on(async {
        let running = agent(Some("tag:aegis-controller")).await;
        let request = ReconcileRequest::new("abc1234").only("../etc");
        let result = running.client.reconcile(&request).await;
        assert_eq!(kind_of(&result), (400, ProblemKind::MalformedRequest));
        assert!(running.runs.lock().unwrap().is_empty());
    });
}

/// The status and the kind of the problem a refused reconcile answered.
#[cfg(test)]
fn kind_of(result: &Result<StatusReport, ClientError>) -> (u16, ProblemKind) {
    match result {
        Err(ClientError::Refused(problem)) => (problem.status(), problem.kind()),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[cfg(test)]
async fn refused(caller: Option<&'static str>) {
    let running = agent(caller).await;
    let result = running
        .client
        .reconcile(&ReconcileRequest::new("abc1234"))
        .await;
    assert_eq!(kind_of(&result), (403, ProblemKind::NotAdmitted));
    assert!(running.runs.lock().unwrap().is_empty());
}

#[test]
fn an_untagged_or_wrongly_tagged_peer_cannot_start_a_reconcile() {
    runtime().block_on(async {
        refused(None).await;
        refused(Some("tag:aegis-agent")).await;
    });
}

#[cfg(test)]
async fn bad_request(running: &Running, commit: &str) {
    let result = running
        .client
        .reconcile(&ReconcileRequest::new(commit))
        .await;
    assert_eq!(kind_of(&result), (400, ProblemKind::MalformedRequest));
}

#[test]
fn a_commit_that_is_not_hex_is_refused_before_anything_runs() {
    runtime().block_on(async {
        let running = agent(Some("tag:aegis-controller")).await;
        bad_request(&running, "--upload-pack=x").await;
        bad_request(&running, "ABCDEF1").await;
        bad_request(&running, "abc").await;
        bad_request(&running, "").await;
        assert!(running.runs.lock().unwrap().is_empty());
    });
}

#[test]
fn a_failed_checkout_is_a_bad_gateway() {
    runtime().block_on(async {
        let (dead, _) = controller().await;
        let (client, ..) =
            agent_for(Some("tag:aegis-controller"), Some("no such commit"), dead).await;
        let result = client.reconcile(&ReconcileRequest::new("abc1234")).await;
        assert_eq!(kind_of(&result), (502, ProblemKind::CheckoutFailed));
        let said = result.unwrap_err().to_string();
        assert!(!said.contains("no such commit"), "git's words: {said}");
    });
}

#[test]
fn an_unreachable_controller_does_not_fail_the_reconcile() {
    runtime().block_on(async {
        let nowhere = BaseUrl::new(refused::url());
        let (client, runs, _) = agent_for(Some("tag:aegis-controller"), None, nowhere).await;
        let answer = client
            .reconcile(&ReconcileRequest::new("abc1234"))
            .await
            .unwrap();
        assert_eq!(answer.commit(), "abc1234");
        assert_eq!(*runs.lock().unwrap(), ["abc1234"]);
    });
}

#[test]
fn the_verb_path_of_the_old_reconcile_is_gone() {
    runtime().block_on(async {
        let running = agent(Some("tag:aegis-controller")).await;
        let url = format!("{}/v1/reconcile", running.base);
        let body = ReconcileRequest::new("abc1234");
        let answer = reqwest::Client::new().post(url).json(&body).send().await;
        assert_eq!(answer.unwrap().status(), StatusCode::NOT_FOUND);
        assert!(running.runs.lock().unwrap().is_empty());
    });
}

/// A reconciler whose stack fails the first `failures` times.
#[cfg(test)]
struct Flaky {
    failures: usize,
    runs: Arc<AtomicUsize>,
}

#[cfg(test)]
impl Reconcile for Flaky {
    fn reconcile(
        &self,
        commit: CommitSha,
    ) -> impl Future<Output = Result<Report, ReconcileError>> + Send {
        let run = self.runs.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        let failed = || Deployment::Failed(Detail::new("controller unreachable"));
        let running = (run > self.failures).then_some(Deployment::Running);
        let deployment = running.unwrap_or_else(failed);
        let stack = StackReport::new(RepoPath::new("hosts/h/web").unwrap(), deployment);
        let origin = Origin::new(HostName::new("h").unwrap(), commit);
        ready(Ok(Report::new(origin, std::iter::once(stack).collect())))
    }

    fn reconcile_only(
        &self,
        commit: CommitSha,
        _stack: StackName,
    ) -> impl Future<Output = Result<Report, ReconcileError>> + Send {
        self.reconcile(commit)
    }
}

/// Start an agent whose stack fails `failures` times and may try `pauses` more times; how often
/// it reconciled and the state it reported last.
#[cfg(test)]
async fn started_flaky(failures: usize, pauses: usize) -> (usize, StackState) {
    let (base, reports) = controller().await;
    let runs = Arc::new(AtomicUsize::new(0));
    let flaky = Flaky {
        failures,
        runs: runs.clone(),
    };
    let commit = CommitSha::new("abc1234").unwrap();
    let start = StartUp::pinned(commit).with_pauses(vec![Duration::ZERO; pauses]);
    reconcile_at_start(flaky, ApiClient::new(base).unwrap(), start).await;
    let count = runs.load(Ordering::SeqCst);
    let state = reports.lock().unwrap().last().unwrap().stacks()[0].state();
    (count, state)
}

#[test]
fn a_started_agent_reconciles_again_until_no_stack_fails() {
    runtime().block_on(async {
        assert_eq!(started_flaky(2, 5).await, (3, StackState::Running));
    });
}

#[test]
fn a_started_agent_gives_up_when_the_pauses_are_spent() {
    runtime().block_on(async {
        assert_eq!(started_flaky(9, 2).await, (3, StackState::Failed));
    });
}
