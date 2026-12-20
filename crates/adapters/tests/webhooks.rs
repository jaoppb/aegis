//! `POST /v1/webhooks` over a real socket: what admits a webhook, and that an accepted one makes
//! the poll loop look at the repository now instead of at the next poll.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_adapters::api::{AgentAddress, Hub};
use aegis_adapters::{BaseUrl, FsRepo, GitFollower, Remote, SerdeStackParser, SopsCheck};
use aegis_api::version_1::{
    MAX_WEBHOOK_BYTES, PROBLEM_JSON, Problem, ProblemKind, RECONCILIATIONS_PATH, ReconcileRequest,
    StackState, StackStatus, StatusReport, WEBHOOKS_PATH,
};
use aegis_application::{Poller, Repository};
use aegis_domain::{HostName, Secret};
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use hmac::{Hmac, KeyInit, Mac};
use reqwest::StatusCode;
use sha2::Sha256;
use tokio::net::TcpListener;
use tokio::process::Command;

#[cfg(test)]
const SECRET: &str = "s3cret";
#[cfg(test)]
const AN_HOUR: Duration = Duration::from_secs(3600);
#[cfg(test)]
const COMPOSE: &str = "services:\n  web:\n    image: nginx:1.27\n";

#[cfg(test)]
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

#[cfg(test)]
type Calls = Arc<Mutex<Vec<String>>>;

#[cfg(test)]
async fn answer(
    State(calls): State<Calls>,
    Json(request): Json<ReconcileRequest>,
) -> Json<StatusReport> {
    calls.lock().unwrap().push(request.commit().to_owned());
    let stack = StackStatus::new("hosts/h/web", StackState::Running, Vec::new());
    Json(StatusReport::new("h", request.commit(), vec![stack]))
}

/// Serve `routes` on a free local port and say where.
#[cfg(test)]
async fn serve(routes: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, routes).await });
    url
}

#[cfg(test)]
struct World {
    root: PathBuf,
    calls: Calls,
    hub: Hub,
    hook: String,
}

#[cfg(test)]
impl World {
    async fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("aegis-hook-{}-{name}", std::process::id()));
        tokio::fs::remove_dir_all(&root).await.ok();
        tokio::fs::create_dir_all(root.join("origin"))
            .await
            .unwrap();
        git(&root.join("origin"), &["init", "-q", "-b", "trunk"]).await;
        let calls = Calls::default();
        let agent = Router::new()
            .route(RECONCILIATIONS_PATH, post(answer))
            .with_state(Arc::clone(&calls));
        let address = AgentAddress::new(
            HostName::new("h").unwrap(),
            BaseUrl::new(serve(agent).await),
        );
        let hub = Hub::new(&[address]).unwrap();
        let routes = hub.webhook_routes(Secret::new(SECRET), "trunk");
        let hook = format!("{}{WEBHOOKS_PATH}", serve(routes).await);
        Self {
            root,
            calls,
            hub,
            hook,
        }
    }

    fn origin(&self) -> PathBuf {
        self.root.join("origin")
    }

    fn poller(&self) -> Poller<GitFollower> {
        let work = self.root.join("work");
        let remote = Remote::new(self.origin().to_str().unwrap(), "trunk").unwrap();
        let repository =
            Repository::new(FsRepo::new(&work), SerdeStackParser::offline(), SopsCheck);
        Poller::new(GitFollower::new(&work, remote), repository)
    }

    async fn commit(&self, note: &str) -> String {
        let target = self.origin().join("hosts/h/web");
        tokio::fs::create_dir_all(&target).await.unwrap();
        tokio::fs::write(target.join("compose.yaml"), COMPOSE)
            .await
            .unwrap();
        tokio::fs::write(target.join("note"), note).await.unwrap();
        git(&self.origin(), &["add", "-A"]).await;
        git(&self.origin(), &["commit", "-q", "-m", note]).await;
        git(&self.origin(), &["rev-parse", "HEAD"]).await
    }

    async fn called(&self, count: usize) -> bool {
        waited(&self.calls, count).await
    }

    async fn post(&self, headers: &[(&str, &str)], body: Vec<u8>) -> StatusCode {
        let request = reqwest::Client::new().post(&self.hook).body(body);
        with_headers(request, headers)
            .send()
            .await
            .unwrap()
            .status()
    }

    /// The kind of the problem the listener answers `request` with, which must come as a problem
    /// body that repeats the status of the answer.
    async fn kind_of(&self, request: reqwest::RequestBuilder) -> ProblemKind {
        let answer = request.send().await.unwrap();
        assert_eq!(
            answer.headers()[reqwest::header::CONTENT_TYPE],
            PROBLEM_JSON
        );
        let status = answer.status().as_u16();
        let problem: Problem = answer.json().await.unwrap();
        assert_eq!(problem.status(), status);
        problem.kind()
    }

    /// A push event signed with the secret, with `body`.
    fn push(&self, body: &[u8]) -> reqwest::RequestBuilder {
        let signature = sign(SECRET, body);
        let request = reqwest::Client::new().post(&self.hook).body(body.to_vec());
        let headers = [
            ("x-hub-signature-256", signature.as_str()),
            ("x-github-event", "push"),
        ];
        with_headers(request, &headers)
    }

    async fn signed(&self, event: Option<&str>, body: &[u8]) -> StatusCode {
        let signature = sign(SECRET, body);
        let mut headers = vec![("x-hub-signature-256", signature.as_str())];
        headers.extend(event.map(|name| ("x-github-event", name)));
        self.post(&headers, body.to_vec()).await
    }
}

/// Wait until the agent was called `count` times, at most five seconds.
#[cfg(test)]
async fn waited(calls: &Calls, count: usize) -> bool {
    let mut tries: u32 = 0;
    while calls.lock().unwrap().len() < count && tries < 250 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        tries = tries.saturating_add(1);
    }
    calls.lock().unwrap().len() >= count
}

#[cfg(test)]
fn with_headers(
    request: reqwest::RequestBuilder,
    headers: &[(&str, &str)],
) -> reqwest::RequestBuilder {
    let named = headers.iter();
    named.fold(request, |request, (name, value)| {
        request.header(*name, *value)
    })
}

#[cfg(test)]
fn hex_pair(byte: u8) -> String {
    format!("{byte:02x}")
}

#[cfg(test)]
fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    let digest = mac.finalize().into_bytes();
    let hex: String = digest.into_iter().map(hex_pair).collect();
    format!("sha256={hex}")
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn an_unsigned_webhook_is_refused() {
    runtime().block_on(async {
        let world = World::new("unsigned").await;
        assert_eq!(
            world.post(&[], b"{}".to_vec()).await,
            StatusCode::UNAUTHORIZED
        );
    });
}

#[test]
fn a_webhook_signed_with_another_secret_is_refused() {
    runtime().block_on(async {
        let world = World::new("forged").await;
        let forged = sign("guess", b"{}");
        let headers = [("x-hub-signature-256", forged.as_str())];
        assert_eq!(
            world.post(&headers, b"{}".to_vec()).await,
            StatusCode::UNAUTHORIZED
        );
    });
}

#[test]
fn a_body_over_the_limit_is_refused() {
    runtime().block_on(async {
        let world = World::new("big").await;
        let body = vec![b' '; MAX_WEBHOOK_BYTES + 1];
        assert_eq!(
            world.signed(None, &body).await,
            StatusCode::PAYLOAD_TOO_LARGE
        );
    });
}

#[test]
fn every_refusal_of_the_webhook_listener_is_a_problem_with_its_kind() {
    runtime().block_on(async {
        let world = World::new("kinds").await;
        let client = reqwest::Client::new();
        let unsigned = client.post(&world.hook).body("{}");
        let oversized = world.push(&vec![b' '; MAX_WEBHOOK_BYTES + 1]);
        let elsewhere = client.post(world.hook.replace(WEBHOOKS_PATH, "/v1/fleet"));
        let kinds = [
            world.kind_of(unsigned).await,
            world.kind_of(world.push(b"{}")).await,
            world.kind_of(oversized).await,
            world.kind_of(elsewhere).await,
            world.kind_of(client.get(&world.hook)).await,
        ];
        let expected = [
            ProblemKind::SignatureInvalid,
            ProblemKind::MalformedRequest,
            ProblemKind::TooLarge,
            ProblemKind::NoSuchRoute,
            ProblemKind::MethodNotAllowed,
        ];
        assert_eq!(kinds, expected);
    });
}

#[test]
fn a_ping_is_answered_and_a_foreign_event_or_branch_is_ignored() {
    runtime().block_on(async {
        let world = World::new("ignored").await;
        assert_eq!(world.signed(Some("ping"), b"{}").await, StatusCode::OK);
        let release = world.signed(Some("release"), b"{}").await;
        assert_eq!(release, StatusCode::ACCEPTED);
        let other = br#"{"ref":"refs/heads/dev"}"#;
        assert_eq!(
            world.signed(Some("push"), other).await,
            StatusCode::ACCEPTED
        );
        let broken = world.signed(Some("push"), b"{}").await;
        assert_eq!(broken, StatusCode::BAD_REQUEST);
    });
}

/// Run the poll loop with a long interval beside `scenario`, until the scenario ends.
#[cfg(test)]
async fn driven(world: &World, scenario: impl std::future::Future<Output = ()>) {
    let poller = world.poller();
    tokio::select! {
        never = world.hub.run(&poller, AN_HOUR) => match never {},
        () = scenario => {}
    }
}

#[cfg(test)]
async fn waking(world: &World, first: String) {
    assert!(world.called(1).await, "the loop looks at start");
    let second = world.commit("two").await;
    let other = br#"{"ref":"refs/heads/dev"}"#;
    world.signed(Some("push"), other).await;
    assert!(
        !world.called(2).await,
        "a push to another branch must not wake"
    );
    pushed_to_the_branch(world, [first, second]).await;
}

#[cfg(test)]
async fn pushed_to_the_branch(world: &World, commits: [String; 2]) {
    let main = br#"{"ref":"refs/heads/trunk"}"#;
    assert_eq!(world.signed(Some("push"), main).await, StatusCode::ACCEPTED);
    assert!(world.called(2).await, "the push wakes the loop");
    assert_eq!(*world.calls.lock().unwrap(), commits);
}

#[cfg(test)]
async fn generic(world: &World) {
    assert!(world.called(1).await);
    world.commit("two").await;
    assert_eq!(world.signed(None, b"anything").await, StatusCode::ACCEPTED);
    assert!(
        world.called(2).await,
        "a signed generic webhook wakes the loop"
    );
}

#[test]
fn a_signed_push_to_the_followed_branch_makes_the_loop_look_before_the_interval() {
    runtime().block_on(async {
        let world = World::new("wake").await;
        let first = world.commit("one").await;
        driven(&world, waking(&world, first)).await;
    });
}

#[test]
fn a_signed_webhook_without_an_event_header_makes_the_loop_look() {
    runtime().block_on(async {
        let world = World::new("generic").await;
        world.commit("one").await;
        driven(&world, generic(&world)).await;
    });
}
