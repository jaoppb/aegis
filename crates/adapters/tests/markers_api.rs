//! The markers through the API on real sockets: the agent's routes, and the controller's
//! operator-guarded relay to them, driven by the client the CLI uses.

#[path = "names/mod.rs"]
pub mod names;

use std::future::{Future, ready};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aegis_adapters::api::{
    AgentAddress, ApiClient, ClientError, Hub, Operated, Routes, enroll_routes, marker_routes,
    serve_controller_for,
};
use aegis_adapters::{BaseUrl, Cause, FsRepo, Kind, Marker, Markers, SerdeStackParser, SopsCheck};
use aegis_api::version_1::{MarkerCause, MarkerKind, ProblemKind};
use aegis_application::{
    EnrollError, EnrollmentRequest, Grant, PeerAddress, Poller, Reason, Repository,
    SidecarEnroller, WhoIs, WhoIsError,
};
use aegis_domain::{CommitSha, HostName, Login, Logins, PeerIdentity, ProjectName, StackName};
use axum::Router;
use tokio::net::TcpListener;

/// Who calls the controller: a person with a login.
#[cfg(test)]
struct Person(&'static str);

#[cfg(test)]
impl WhoIs for Person {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        ready(Ok(
            PeerIdentity::default().with_login(Login::new(self.0).unwrap())
        ))
    }
}

#[cfg(test)]
struct Closed;

#[cfg(test)]
impl SidecarEnroller for Closed {
    fn enroll(
        &self,
        _request: &EnrollmentRequest,
    ) -> impl Future<Output = Result<Grant, EnrollError>> + Send {
        ready(Err(EnrollError::Controller(Reason::new(&"closed"))))
    }
}

#[cfg(test)]
struct World {
    state: PathBuf,
    operator: ApiClient,
    agent: ApiClient,
}

#[cfg(test)]
fn project(stack: &str) -> ProjectName {
    ProjectName::for_stack(&StackName::new(stack).unwrap()).unwrap()
}

#[cfg(test)]
fn marker(stack: &str) -> Marker {
    let commit = CommitSha::new("abcdef1").unwrap();
    Marker::new(project(stack), commit, Kind::Rollback).because(Cause::Unhealthy)
}

#[cfg(test)]
async fn serve(router: Router) -> BaseUrl {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = BaseUrl::new(format!("http://{}", listener.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(listener, router).await });
    base
}

#[cfg(test)]
fn poller(root: &Path) -> Arc<Poller<aegis_adapters::GitFollower>> {
    let work = root.join("work");
    let remote = aegis_adapters::Remote::new(root.to_str().unwrap(), "trunk").unwrap();
    let git = aegis_adapters::GitFollower::new(&work, remote);
    let repository = Repository::new(FsRepo::new(&work), SerdeStackParser::offline(), SopsCheck);
    Arc::new(Poller::new(git, repository))
}

#[cfg(test)]
async fn serve_controller(callers: Operated<Person>, routes: Routes) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve_controller_for(listener, callers, routes));
    url
}

#[cfg(test)]
async fn world(name: &str, login: &'static str) -> World {
    let root =
        std::env::temp_dir().join(format!("aegis-markers-api-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&root).await.ok();
    let state = root.join("state");
    tokio::fs::create_dir_all(&state).await.unwrap();
    let held = Markers::new(&state);
    held.write(&marker("web")).await;
    let agent = serve(marker_routes(held)).await;
    let hub = Hub::new(&[AgentAddress::new(
        HostName::new("box").unwrap(),
        agent.clone(),
    )])
    .unwrap();
    let operators = Logins::parse_list("ada@example.com").unwrap();
    let callers = Operated::new(Person(login), operators, names::Loopback);
    let routes: Routes = hub.grouped(enroll_routes(Closed, hub.binding()), poller(&root));
    let url = serve_controller(callers, routes).await;
    World {
        state,
        operator: ApiClient::new(BaseUrl::new(url)).unwrap(),
        agent: ApiClient::new(agent).unwrap(),
    }
}

#[cfg(test)]
fn kind_of(error: &ClientError) -> ProblemKind {
    match error {
        ClientError::Refused(problem) => problem.kind(),
        other => panic!("not a refusal: {other}"),
    }
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn an_operator_lists_the_markers_of_a_host_through_the_controller() {
    runtime().block_on(async {
        let world = world("list", "ada@example.com").await;
        let box_host = HostName::new("box").unwrap();
        let listing = world.operator.host_markers(&box_host).await.unwrap();
        let found = listing.markers();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].project(), "aegis-web");
        assert_eq!(found[0].commit(), "abcdef1");
        assert_eq!(found[0].kind(), MarkerKind::Rollback);
        assert_eq!(found[0].cause(), MarkerCause::Unhealthy);
    });
}

#[test]
fn an_operator_clears_a_marker_through_the_controller() {
    runtime().block_on(async {
        let world = world("clear", "ada@example.com").await;
        let box_host = HostName::new("box").unwrap();
        world
            .operator
            .clear_host_marker(&box_host, &project("web"))
            .await
            .unwrap();
        assert!(!world.state.join("aegis-web.toml").exists());
        let listing = world.operator.host_markers(&box_host).await.unwrap();
        assert_eq!(listing.markers(), []);
    });
}

#[test]
fn clearing_a_project_without_a_marker_is_a_404_with_the_no_such_marker_kind() {
    runtime().block_on(async {
        let world = world("absent", "ada@example.com").await;
        let box_host = HostName::new("box").unwrap();
        let refused = world
            .operator
            .clear_host_marker(&box_host, &project("db"))
            .await
            .unwrap_err();
        assert_eq!(kind_of(&refused), ProblemKind::NoSuchMarker);
        let direct = world.agent.clear_marker(&project("db")).await.unwrap_err();
        assert_eq!(kind_of(&direct), ProblemKind::NoSuchMarker);
    });
}

#[test]
fn a_host_the_controller_has_no_agent_for_is_a_404_no_such_host() {
    runtime().block_on(async {
        let world = world("nohost", "ada@example.com").await;
        let other = HostName::new("elsewhere").unwrap();
        let refused = world.operator.host_markers(&other).await.unwrap_err();
        assert_eq!(kind_of(&refused), ProblemKind::NoSuchHost);
    });
}

#[test]
fn a_caller_that_is_not_an_operator_reaches_neither_marker_route() {
    runtime().block_on(async {
        let world = world("guard", "mallory@example.com").await;
        let box_host = HostName::new("box").unwrap();
        let listed = world.operator.host_markers(&box_host).await.unwrap_err();
        assert_eq!(kind_of(&listed), ProblemKind::NotAdmitted);
        let cleared = world
            .operator
            .clear_host_marker(&box_host, &project("web"))
            .await;
        assert_eq!(kind_of(&cleared.unwrap_err()), ProblemKind::NotAdmitted);
        assert!(world.state.join("aegis-web.toml").exists());
    });
}
