//! `GET /v1/hosts/{host}/stacks/{stack}/diff` on a real socket: a real git origin, the polling
//! adapters and a fake agent that reports a commit of the test's choosing.

#![cfg(test)]

#[path = "names/mod.rs"]
pub mod names;

use std::future::{Future, ready};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use aegis_adapters::api::{AgentAddress, Hub, Operated, serve_controller_for};
use aegis_adapters::{BaseUrl, FsRepo, GitFollower, Remote, SerdeStackParser, SopsCheck};
use aegis_api::version_1::{
    DifferenceKind, ProblemKind, RECONCILIATIONS_PATH, ReconcileRequest, StackDiff, StackState,
    StackStatus, StatusReport, SyncRequest, TailnetSource, host_syncs_path, stack_diff_path,
};
use aegis_application::{PeerAddress, Poller, Repository, WhoIs, WhoIsError};
use aegis_domain::{HostName, Login, Logins, PeerIdentity};
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use reqwest::StatusCode;
use tokio::net::TcpListener;
use tokio::process::Command;

async fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .args(["-c", "commit.gpgsign=false", "-c", "user.name=t"])
        .args(["-c", "user.email=t@example.com", "-C"])
        .arg(directory)
        .args(arguments)
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "git {arguments:?} failed");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

struct Ada;

impl WhoIs for Ada {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        let login = Login::new("ada@example.com").unwrap();
        ready(Ok(PeerIdentity::default().with_login(login)))
    }
}

/// The commit the fake agent reports; the one it is asked for when empty.
type Reported = Arc<Mutex<String>>;

async fn answer(
    State(reported): State<Reported>,
    Json(request): Json<ReconcileRequest>,
) -> Json<StatusReport> {
    let said = reported.lock().unwrap().clone();
    let commit = if said.is_empty() {
        request.commit().to_owned()
    } else {
        said
    };
    let stack = StackStatus::new("hosts/h/web", StackState::Running, Vec::new());
    Json(StatusReport::new("h", commit, vec![stack]))
}

async fn write_files(origin: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let target = origin.join(path);
        tokio::fs::create_dir_all(target.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(target, text).await.unwrap();
    }
}

struct World {
    root: PathBuf,
    url: String,
    reported: Reported,
}

impl World {
    fn origin(&self) -> PathBuf {
        self.root.join("origin")
    }

    async fn commit(&self, files: &[(&str, &str)]) -> String {
        write_files(&self.origin(), files).await;
        git(&self.origin(), &["add", "-A"]).await;
        git(&self.origin(), &["commit", "-q", "-m", "change"]).await;
        git(&self.origin(), &["rev-parse", "HEAD"]).await
    }

    async fn sync(&self) {
        let sent = reqwest::Client::new()
            .post(format!("{}{}", self.url, host_syncs_path("h")))
            .json(&SyncRequest::everything())
            .send()
            .await
            .unwrap();
        assert!(sent.status().is_success());
    }

    async fn get(&self, host: &str, stack: &str) -> reqwest::Response {
        let url = format!("{}{}", self.url, stack_diff_path(host, stack));
        reqwest::get(url).await.unwrap()
    }

    async fn diff(&self, host: &str, stack: &str) -> StackDiff {
        self.get(host, stack).await.json().await.unwrap()
    }
}

/// A fake agent for host `h` that reports `reported`, and where it listens.
async fn start_agent(reported: &Reported) -> AgentAddress {
    let agent = Router::new()
        .route(RECONCILIATIONS_PATH, post(answer))
        .with_state(Arc::clone(reported));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = BaseUrl::new(format!("http://{}", listener.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(listener, agent).await });
    AgentAddress::new(HostName::new("h").unwrap(), base)
}

/// The poller over the scratch `origin` of `root`.
fn poller(root: &Path) -> Arc<Poller<GitFollower>> {
    let work = root.join("work");
    let remote = Remote::new(root.join("origin").to_str().unwrap(), "trunk").unwrap();
    let follower = GitFollower::new(&work, remote);
    let repository = Repository::new(FsRepo::new(&work), SerdeStackParser::offline(), SopsCheck);
    Arc::new(Poller::new(follower, repository))
}

async fn world(name: &str) -> World {
    let root = std::env::temp_dir().join(format!("aegis-diff-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&root).await.ok();
    tokio::fs::create_dir_all(root.join("origin"))
        .await
        .unwrap();
    git(&root.join("origin"), &["init", "-q", "-b", "trunk"]).await;
    let reported = Reported::default();
    let hub = Hub::new(&[start_agent(&reported).await]).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let operators = Operated::new(
        Ada,
        Logins::parse_list("ada@example.com").unwrap(),
        names::Loopback,
    );
    let routes = hub.grouped(Router::new(), poller(&root));
    tokio::spawn(serve_controller_for(listener, operators, routes));
    World {
        root,
        url,
        reported,
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

const PLAIN: &str = "services:\n  web:\n    image: nginx:1.27\n";
const WITH_SECRET: &str = "services:\n  web:\n    image: nginx:1.28\n    environment:\n      DB_PASSWORD: hunter2\n      MODE: $MODE\n";
const NODE: &str =
    "tags = [\"tag:app\"]\n\n[nodes.gnode]\nroutes = [{ service = \"web\", port = 80 }]\n";

async fn kind_of(response: reqwest::Response) -> (StatusCode, ProblemKind) {
    let status = response.status();
    let problem: aegis_api::version_1::Problem = response.json().await.unwrap();
    (status, problem.kind())
}

#[test]
fn a_stack_the_host_runs_at_an_older_commit_shows_both_compose_files() {
    runtime().block_on(async {
        let world = world("older").await;
        let first = world.commit(&[("hosts/h/web/compose.yaml", PLAIN)]).await;
        *world.reported.lock().unwrap() = first.clone();
        let second = world
            .commit(&[("hosts/h/web/compose.yaml", WITH_SECRET)])
            .await;
        world.sync().await;
        let diff = world.diff("h", "web").await;
        assert_eq!(diff.commits().target(), second);
        assert_eq!(diff.commits().reported(), Some(first.as_str()));
        assert_eq!(diff.difference().kind(), DifferenceKind::Same);
        let desired = diff.contents().composes().desired().text().unwrap();
        let running = diff.contents().composes().running().text().unwrap();
        assert!(desired.contains("nginx:1.28") && running.contains("nginx:1.27"));
    });
}

#[test]
fn no_environment_value_is_in_the_answer() {
    runtime().block_on(async {
        let world = world("secret").await;
        world
            .commit(&[("hosts/h/web/compose.yaml", WITH_SECRET)])
            .await;
        world.sync().await;
        let body = world.get("h", "web").await.text().await.unwrap();
        assert!(!body.contains("hunter2"), "{body}");
        assert!(body.contains("<redacted>") && body.contains("MODE: $MODE"));
    });
}

#[test]
fn the_override_of_a_node_carries_the_key_placeholder_and_a_placeholder_tailnet() {
    runtime().block_on(async {
        let world = world("override").await;
        world
            .commit(&[
                ("hosts/h/web/compose.yaml", PLAIN),
                ("hosts/h/web/aegis.toml", NODE),
            ])
            .await;
        world.sync().await;
        let diff = world.diff("h", "web").await;
        let overrides = diff.contents().overrides();
        assert_eq!(overrides.source(), TailnetSource::Placeholder);
        let node = &overrides.nodes()[0];
        assert_eq!(node.node(), "gnode");
        assert!(node.compose().contains("AEGIS_TS_AUTHKEY_GNODE"));
        assert!(node.caddyfile().is_some());
    });
}

#[test]
fn before_a_commit_has_loaded_the_diff_is_not_ready() {
    runtime().block_on(async {
        let world = world("unreported").await;
        world.commit(&[("hosts/h/web/compose.yaml", PLAIN)]).await;
        let (status, kind) = kind_of(world.get("h", "web").await).await;
        assert_eq!(
            (status, kind),
            (StatusCode::CONFLICT, ProblemKind::NotReady)
        );
    });
}

#[test]
fn an_unknown_host_or_stack_is_not_found() {
    runtime().block_on(async {
        let world = world("unknown").await;
        world.commit(&[("hosts/h/web/compose.yaml", PLAIN)]).await;
        world.sync().await;
        let host = kind_of(world.get("nobody", "web").await).await;
        assert_eq!(host, (StatusCode::NOT_FOUND, ProblemKind::NoSuchHost));
        let stack = kind_of(world.get("h", "ghost").await).await;
        assert_eq!(stack, (StatusCode::NOT_FOUND, ProblemKind::NoSuchStack));
        let bad = kind_of(world.get("h", "bad%20name").await).await;
        assert_eq!(bad.1, ProblemKind::MalformedRequest);
    });
}

#[test]
fn a_stack_of_a_host_that_never_reported_has_no_running_compose() {
    runtime().block_on(async {
        let world = world("silent").await;
        let files = [
            ("hosts/h/web/compose.yaml", PLAIN),
            ("hosts/g/db/compose.yaml", PLAIN),
        ];
        world.commit(&files).await;
        world.sync().await;
        let diff = world.diff("g", "db").await;
        assert_eq!(diff.difference().kind(), DifferenceKind::NoReport);
        assert!(diff.contents().composes().desired().text().is_some());
        assert!(diff.contents().composes().running().text().is_none());
        assert!(diff.contents().composes().running().reason().is_some());
    });
}
