//! The reconcile an agent runs once when it starts.

use std::sync::Arc;
use std::time::Instant;

use aegis_application::Reconcile;
use aegis_domain::CommitSha;

use tracing::Instrument;

use super::{Agent, presented, take_turn};

/// Reconcile the host at `commit` once, as the controller would, and report the outcome.
pub(super) async fn reconcile_at_start<Run>(agent: Arc<Agent<Run>>, commit: CommitSha)
where
    Run: Reconcile + Send + Sync + 'static,
{
    let started = Instant::now();
    let span = tracing::info_span!("reconcile", commit = %commit);
    let worker = Arc::clone(&agent);
    let task = tokio::spawn(take_turn(worker, commit, None).instrument(span));
    let Ok(Ok(done)) = task.await else {
        return;
    };
    let report = presented(&agent, &done, started).await;
    agent.controller.report_status(&report).await.ok();
}

#[cfg(test)]
mod tests {
    use std::future::{Future, ready};
    use std::sync::Mutex;

    use aegis_api::version_1::{HOST_STATUS_PATH, StatusReport};
    use aegis_application::ReconcileError;
    use aegis_domain::{Deployment, HostName, Origin, RepoPath, Report, StackName, StackReport};
    use axum::extract::State;
    use axum::routing::put;
    use axum::{Json, Router};
    use reqwest::StatusCode;
    use tokio::net::TcpListener;

    use super::*;
    use crate::api::ApiClient;
    use crate::http::BaseUrl;

    struct Counting(Arc<Mutex<Vec<String>>>);

    fn report(commit: CommitSha) -> Report {
        let stack = StackReport::new(RepoPath::new("hosts/h/web").unwrap(), Deployment::Running);
        let origin = Origin::new(HostName::new("h").unwrap(), commit);
        Report::new(origin, std::iter::once(stack).collect())
    }

    impl Reconcile for Counting {
        fn reconcile(
            &self,
            commit: CommitSha,
        ) -> impl Future<Output = Result<Report, ReconcileError>> + Send {
            self.0.lock().unwrap().push(commit.to_string());
            ready(Ok(report(commit)))
        }

        fn reconcile_only(
            &self,
            commit: CommitSha,
            _stack: StackName,
        ) -> impl Future<Output = Result<Report, ReconcileError>> + Send {
            ready(Ok(report(commit)))
        }
    }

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

    #[tokio::test]
    async fn a_started_agent_applies_the_checkout_commit_and_reports_it() {
        let (base, reports) = controller().await;
        let runs = Arc::new(Mutex::new(Vec::new()));
        let agent = Arc::new(Agent {
            reconciler: Counting(runs.clone()),
            controller: ApiClient::new(base).unwrap(),
            turn: Arc::new(tokio::sync::Mutex::new(())),
            upkeep: None,
        });
        let commit = CommitSha::new("a".repeat(40)).unwrap();
        reconcile_at_start(agent, commit).await;
        assert_eq!(*runs.lock().unwrap(), ["a".repeat(40)]);
        assert_eq!(reports.lock().unwrap().len(), 1);
    }
}
