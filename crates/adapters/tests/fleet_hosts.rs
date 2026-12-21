//! Several hosts from one repository on a real socket: each host has a fake agent, the controller
//! polls them and an operator reads the fleet.

#[path = "names/mod.rs"]
pub mod names;

use std::future::{Future, ready};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_adapters::api::{AgentAddress, ApiClient, Hub, Operated, serve_controller_for};
use aegis_adapters::{BaseUrl, FsRepo, GitFollower, Remote, SerdeStackParser, SopsCheck};
use aegis_api::version_1::{
    Agent, Confirmation, ControllerStatus, HEALTH_PATH, Health, RECONCILIATIONS_PATH,
    ReconcileRequest, Role, StatusReport,
};
use aegis_application::{PeerAddress, Poller, Repository, WhoIs, WhoIsError};
use aegis_domain::{HostName, Login, Logins, PeerIdentity};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::future::join_all;
use tokio::net::TcpListener;
use tokio::process::Command;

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
struct Operator;

#[cfg(test)]
impl WhoIs for Operator {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        let login = Login::new("ada@example.com").unwrap();
        ready(Ok(PeerIdentity::default().with_login(login)))
    }
}

/// One fake agent: it can be switched off, made slow, and remembers the commits it was told.
#[derive(Clone)]
struct Fake {
    host: &'static str,
    down: Arc<AtomicBool>,
    delay: Duration,
    told: Arc<Mutex<Vec<String>>>,
}

#[cfg(test)]
impl Fake {
    fn new(host: &'static str) -> Self {
        Self {
            host,
            down: Arc::default(),
            delay: Duration::ZERO,
            told: Arc::default(),
        }
    }

    fn slow(self, delay: Duration) -> Self {
        Self { delay, ..self }
    }

    fn go_down(&self) {
        self.down.store(true, Ordering::SeqCst);
    }

    fn come_up(&self) {
        self.down.store(false, Ordering::SeqCst);
    }

    fn told(&self) -> Vec<String> {
        self.told.lock().unwrap().clone()
    }
}

#[cfg(test)]
async fn reconcile(
    State(fake): State<Fake>,
    Json(request): Json<ReconcileRequest>,
) -> Result<Json<StatusReport>, StatusCode> {
    fake.told.lock().unwrap().push(request.commit().to_owned());
    tokio::time::sleep(fake.delay).await;
    if fake.down.load(Ordering::SeqCst) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok(Json(StatusReport::new(fake.host, request.commit(), vec![])))
}

#[cfg(test)]
async fn health(State(fake): State<Fake>) -> Result<Json<Health>, StatusCode> {
    if fake.down.load(Ordering::SeqCst) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok(Json(Health::for_role(Role::Agent)))
}

#[cfg(test)]
async fn serve(fake: &Fake) -> AgentAddress {
    let app = Router::new()
        .route(RECONCILIATIONS_PATH, post(reconcile))
        .route(HEALTH_PATH, get(health))
        .with_state(fake.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = BaseUrl::new(format!("http://{}", listener.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(listener, app).await });
    AgentAddress::new(HostName::new(fake.host).unwrap(), base)
}

#[cfg(test)]
/// A controller over a scratch origin, with an operator's client.
struct Fleet {
    root: PathBuf,
    hub: Hub,
    poller: Poller<GitFollower>,
    client: ApiClient,
}

#[cfg(test)]
impl Fleet {
    async fn start(name: &str, agents: &[&Fake]) -> Self {
        let root = std::env::temp_dir().join(format!("aegis-fleet-{}-{name}", std::process::id()));
        tokio::fs::remove_dir_all(&root).await.ok();
        let origin = root.join("origin");
        tokio::fs::create_dir_all(&origin).await.unwrap();
        git(&origin, &["init", "-q", "-b", "trunk"]).await;
        let addresses = join_all(agents.iter().map(|fake| serve(fake))).await;
        let hub = Hub::new(&addresses).unwrap();
        let client = operator_of(&hub, &root).await;
        Self {
            hub,
            poller: poller_for(&root, "work"),
            root,
            client,
        }
    }

    async fn commit(&self, files: &[(&str, &str)]) -> String {
        let origin = self.root.join("origin");
        join_all(files.iter().map(|file| write(&origin, file))).await;
        self.commit_all().await
    }

    async fn commit_removing(&self, directory: &str) -> String {
        let origin = self.root.join("origin");
        tokio::fs::remove_dir_all(origin.join(directory))
            .await
            .unwrap();
        self.commit_all().await
    }

    async fn commit_all(&self) -> String {
        let origin = self.root.join("origin");
        git(&origin, &["add", "-A"]).await;
        git(&origin, &["commit", "-q", "-m", "change"]).await;
        git(&origin, &["rev-parse", "HEAD"]).await
    }

    async fn tick_and_settle(&self) -> ControllerStatus {
        self.hub.tick(&self.poller).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.client.controller_status().await.unwrap()
    }
}

#[cfg(test)]
fn poller_for(root: &Path, directory: &str) -> Poller<GitFollower> {
    let work = root.join(directory);
    let remote = Remote::new(root.join("origin").to_str().unwrap(), "trunk").unwrap();
    let repository = Repository::new(FsRepo::new(&work), SerdeStackParser::offline(), SopsCheck);
    Poller::new(GitFollower::new(&work, remote), repository)
}

#[cfg(test)]
fn confirmation(status: &ControllerStatus, host: &str) -> Confirmation {
    let found = status.hosts().iter().find(|each| each.host() == host);
    found.unwrap().confirmation().clone()
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[cfg(test)]
const TWO_HOSTS: [(&str, &str); 2] = [
    ("hosts/alpha/web/compose.yaml", COMPOSE),
    ("hosts/beta/web/compose.yaml", COMPOSE),
];

#[test]
fn two_hosts_of_one_repository_are_each_told_the_commit_and_confirm_it() {
    runtime().block_on(async {
        let (alpha, beta) = (Fake::new("alpha"), Fake::new("beta"));
        let fleet = Fleet::start("two", &[&alpha, &beta]).await;
        let commit = fleet.commit(&TWO_HOSTS).await;
        let status = fleet.tick_and_settle().await;
        assert_eq!(confirmation(&status, "alpha"), Confirmation::Confirmed);
        assert_eq!(confirmation(&status, "beta"), Confirmation::Confirmed);
        assert_eq!(alpha.told(), std::slice::from_ref(&commit));
        assert_eq!(beta.told(), [commit]);
    });
}

#[test]
fn a_host_that_goes_offline_shows_as_failing_and_the_other_stays_confirmed() {
    runtime().block_on(async {
        let (alpha, beta) = (Fake::new("alpha"), Fake::new("beta"));
        let fleet = Fleet::start("offline", &[&alpha, &beta]).await;
        fleet.commit(&TWO_HOSTS).await;
        fleet.tick_and_settle().await;
        beta.go_down();
        let status = fleet.tick_and_settle().await;
        assert_eq!(confirmation(&status, "alpha"), Confirmation::Confirmed);
        assert!(matches!(
            confirmation(&status, "beta"),
            Confirmation::Failing(_)
        ));
        beta.come_up();
        let status = fleet.tick_and_settle().await;
        assert_eq!(confirmation(&status, "beta"), Confirmation::Confirmed);
    });
}

#[test]
fn a_slow_host_does_not_delay_the_others() {
    runtime().block_on(async {
        let alpha = Fake::new("alpha");
        let beta = Fake::new("beta").slow(Duration::from_secs(3));
        let fleet = Fleet::start("slow", &[&alpha, &beta]).await;
        fleet.commit(&TWO_HOSTS).await;
        let status = fleet.tick_and_settle().await;
        assert_eq!(confirmation(&status, "alpha"), Confirmation::Confirmed);
        assert_eq!(confirmation(&status, "beta"), Confirmation::Pending);
        let again = fleet.tick_and_settle().await;
        assert_eq!(confirmation(&again, "beta"), Confirmation::Pending);
        assert_eq!(beta.told().len(), 1, "one call at a time to a host");
    });
}

#[test]
fn a_host_directory_removed_from_the_repository_is_still_told_the_new_commit() {
    runtime().block_on(async {
        let (alpha, beta) = (Fake::new("alpha"), Fake::new("beta"));
        let fleet = Fleet::start("removed", &[&alpha, &beta]).await;
        fleet.commit(&TWO_HOSTS).await;
        fleet.tick_and_settle().await;
        let removed = fleet.commit_removing("hosts/beta").await;
        let status = fleet.tick_and_settle().await;
        assert_eq!(beta.told().last(), Some(&removed));
        assert_eq!(confirmation(&status, "beta"), Confirmation::Confirmed);
        assert_eq!(confirmation(&status, "alpha"), Confirmation::Confirmed);
    });
}

#[test]
fn a_declared_host_without_an_agent_is_unmapped_and_the_others_still_converge() {
    runtime().block_on(async {
        let alpha = Fake::new("alpha");
        let fleet = Fleet::start("unmapped", &[&alpha]).await;
        fleet.commit(&TWO_HOSTS).await;
        let status = fleet.tick_and_settle().await;
        let beta = status.hosts().iter().find(|each| each.host() == "beta");
        assert_eq!(beta.unwrap().agent(), Agent::Unmapped);
        assert_eq!(confirmation(&status, "alpha"), Confirmation::Confirmed);
    });
}

#[cfg(test)]
async fn operator_of(hub: &Hub, root: &Path) -> ApiClient {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let logins = Logins::parse_list("ada@example.com").unwrap();
    let routes = hub.grouped(Router::new(), Arc::new(poller_for(root, "work-sync")));
    let callers = Operated::new(Operator, logins, names::Loopback);
    tokio::spawn(serve_controller_for(listener, callers, routes));
    ApiClient::new(BaseUrl::new(url)).unwrap()
}

#[cfg(test)]
async fn write(origin: &Path, file: &(&str, &str)) {
    let target = origin.join(file.0);
    tokio::fs::create_dir_all(target.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(target, file.1).await.unwrap();
}
