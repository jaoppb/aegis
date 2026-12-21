//! `DELETE /v1/nodes/{hostname}`: an agent asks the controller to remove the node of a purged
//! stack, over real sockets, with the controller behind its tag check and a fake Tailscale API.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

#[cfg(test)]
#[path = "world/mod.rs"]
pub mod world;

use aegis_adapters::BaseUrl;
use aegis_adapters::api::{ApiClient, ControllerDesk, node_routes, serve_controller};
use aegis_adapters::tailscale::{ClientId, ClientSecret, OAuthCredentials, TailscaleApi};
use aegis_api::version_1::{PROBLEM_JSON, Problem, ProblemKind};
use aegis_application::{MintLimits, NodeDeleter, PeerAddress, WhoIs, WhoIsError};
use aegis_domain::{HostName, NodeLabel, PeerIdentity, TailnetTag, TailnetTags};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[cfg(test)]
/// A stack `old` of the host `h` that is purged and exposed `vault`.
const OLD: [(&str, &str); 2] = [
    (
        "hosts/h/old/compose.yaml",
        "services:\n  vault:\n    image: nginx:1.27\n",
    ),
    (
        "hosts/h/old/aegis.toml",
        "tags = [\"tag:app\"]\n\n[lifecycle]\nstate = \"purged\"\n\n[nodes.vault]\nroutes = [{ service = \"vault\", port = 80 }]\n",
    ),
];

#[cfg(test)]
struct Peer(Option<&'static str>);

#[cfg(test)]
impl WhoIs for Peer {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        let tags = self.0.map(|name| TailnetTag::new(name).unwrap());
        let identity = PeerIdentity::new(tags.into_iter().collect());
        ready(Ok(identity.with_node(HostName::new("h").unwrap())))
    }
}

#[cfg(test)]
type Log = Arc<Mutex<Vec<String>>>;

#[cfg(test)]
#[derive(Clone)]
struct Upstream {
    log: Log,
    devices: Vec<Value>,
}

#[cfg(test)]
async fn serve(app: Router) -> BaseUrl {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = BaseUrl::new(format!("http://{}", listener.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(listener, app).await });
    base
}

#[cfg(test)]
async fn token() -> Json<Value> {
    Json(json!({ "access_token": "t" }))
}

#[cfg(test)]
async fn devices(State(upstream): State<Upstream>) -> Json<Value> {
    Json(json!({ "devices": upstream.devices }))
}

#[cfg(test)]
async fn remove_device(
    State(upstream): State<Upstream>,
    Path(identifier): Path<String>,
) -> StatusCode {
    upstream
        .log
        .lock()
        .unwrap()
        .push(format!("delete {identifier}"));
    StatusCode::OK
}

#[cfg(test)]
fn device(identifier: &str, hostname: &str) -> Value {
    json!({ "id": identifier, "hostname": hostname, "name": format!("{hostname}.taildfab0.ts.net"), "tags": ["tag:app"] })
}

#[cfg(test)]
struct Served {
    base: BaseUrl,
    root: String,
    log: Log,
}

#[cfg(test)]
async fn controller(peer: Option<&'static str>, devices_found: Vec<Value>) -> Served {
    controller_removing(peer, devices_found, "tag:app").await
}

#[cfg(test)]
async fn controller_removing(
    peer: Option<&'static str>,
    devices_found: Vec<Value>,
    only: &str,
) -> Served {
    let log = Log::default();
    let upstream = Upstream {
        log: log.clone(),
        devices: devices_found,
    };
    let app = Router::new()
        .route("/api/v2/oauth/token", post(token))
        .route("/api/v2/tailnet/-/devices", get(devices))
        .route("/api/v2/device/{id}", delete(remove_device))
        .with_state(upstream);
    let credentials = OAuthCredentials::new(ClientId::new("id"), ClientSecret::new("secret"));
    let api = TailscaleApi::with_base(serve(app).await, credentials).unwrap();
    let allowed = TailnetTags::new(vec![TailnetTag::new(only).unwrap()]);
    let api = api.for_stack_nodes(allowed);
    let hub = world::loaded_hub("nodes", &OLD, MintLimits::standard()).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}", listener.local_addr().unwrap());
    let base = BaseUrl::new(root.clone());
    let routes = node_routes(api, hub.binding());
    tokio::spawn(serve_controller(listener, Peer(peer), routes));
    Served { base, root, log }
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// The problem a refusal carries, which must be sent as a problem body.
#[cfg(test)]
async fn problem_of(answer: reqwest::Response) -> Problem {
    assert_eq!(
        answer.headers()[reqwest::header::CONTENT_TYPE],
        PROBLEM_JSON
    );
    answer.json().await.unwrap()
}

#[cfg(test)]
async fn delete_on_the_wire(root: &str, hostname: &str) -> reqwest::Response {
    let url = format!("{root}/v1/nodes/{hostname}");
    reqwest::Client::new().delete(url).send().await.unwrap()
}

#[test]
fn a_node_that_is_already_gone_is_answered_204_with_no_body() {
    runtime().block_on(async {
        let served = controller(Some("tag:aegis-agent"), vec![device("42", "other")]).await;
        let answer = delete_on_the_wire(&served.root, "vault").await;
        assert_eq!(answer.status(), StatusCode::NO_CONTENT);
        assert_eq!(answer.text().await.unwrap(), "");
        assert!(served.log.lock().unwrap().is_empty());
    });
}

/// How a controller older than 0.4.0 says a node is not there.
#[cfg(test)]
async fn old_gone() -> (StatusCode, &'static str) {
    (StatusCode::NOT_FOUND, "no such node")
}

#[test]
fn the_404_text_of_an_older_controller_still_counts_as_deleted() {
    runtime().block_on(async {
        let old = Router::new().route("/v1/nodes/{hostname}", delete(old_gone));
        let desk = ControllerDesk::new(ApiClient::new(serve(old).await).unwrap());
        desk.delete_node(&node("vault")).await.unwrap();
    });
}

#[cfg(test)]
fn node(name: &str) -> NodeLabel {
    NodeLabel::new(name).unwrap()
}

#[test]
fn the_node_of_a_purged_stack_is_deleted_through_the_controller() {
    runtime().block_on(async {
        let served = controller(Some("tag:aegis-agent"), vec![device("42", "vault")]).await;
        let desk = ControllerDesk::new(ApiClient::new(served.base).unwrap());
        desk.delete_node(&node("vault")).await.unwrap();
        assert_eq!(*served.log.lock().unwrap(), ["delete 42"]);
    });
}

#[test]
fn a_node_that_is_already_gone_counts_as_deleted() {
    runtime().block_on(async {
        let served = controller(Some("tag:aegis-agent"), vec![device("42", "other")]).await;
        let desk = ControllerDesk::new(ApiClient::new(served.base).unwrap());
        desk.delete_node(&node("vault")).await.unwrap();
        assert!(served.log.lock().unwrap().is_empty());
    });
}

#[test]
fn an_ambiguous_hostname_deletes_nothing_and_fails() {
    runtime().block_on(async {
        let both = vec![device("1", "vault"), device("2", "vault")];
        let served = controller(Some("tag:aegis-agent"), both).await;
        let desk = ControllerDesk::new(ApiClient::new(served.base).unwrap());
        assert!(desk.delete_node(&node("vault")).await.is_err());
        assert!(served.log.lock().unwrap().is_empty());
    });
}

#[test]
fn a_peer_that_is_not_an_agent_is_refused_and_nothing_is_deleted() {
    runtime().block_on(async {
        let served = controller(Some("tag:other"), vec![device("42", "vault")]).await;
        let answer = reqwest::Client::new()
            .delete(format!("{}/v1/nodes/vault", served.root))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN);
        assert_eq!(problem_of(answer).await.kind(), ProblemKind::NotAdmitted);
        assert!(served.log.lock().unwrap().is_empty());
    });
}

#[test]
fn a_hostname_that_is_not_a_dns_label_is_a_bad_request() {
    runtime().block_on(async {
        let served = controller(Some("tag:aegis-agent"), vec![device("42", "vault")]).await;
        let answer = reqwest::Client::new()
            .delete(format!("{}/v1/nodes/Vault_1", served.root))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
        let problem = problem_of(answer).await;
        assert_eq!(problem.kind(), ProblemKind::MalformedRequest);
        assert!(served.log.lock().unwrap().is_empty());
    });
}

#[test]
fn a_device_outside_the_allowed_tags_is_left_alone() {
    runtime().block_on(async {
        let other =
            json!({ "id": "9", "hostname": "vault", "name": "vault.t.ts.net", "tags": ["tag:server"] });
        let served = controller_removing(Some("tag:aegis-agent"), vec![other], "tag:app").await;
        let desk = ControllerDesk::new(ApiClient::new(served.base).unwrap());
        desk.delete_node(&node("vault")).await.unwrap();
        assert!(served.log.lock().unwrap().is_empty());
    });
}

#[test]
fn an_ambiguous_hostname_is_a_conflict_on_the_wire() {
    runtime().block_on(async {
        let both = vec![device("1", "vault"), device("2", "vault")];
        let served = controller(Some("tag:aegis-agent"), both).await;
        let answer = reqwest::Client::new()
            .delete(format!("{}/v1/nodes/vault", served.root))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::CONFLICT);
        assert_eq!(problem_of(answer).await.kind(), ProblemKind::AmbiguousNode);
    });
}

#[test]
fn a_controller_without_the_route_does_not_count_as_node_gone() {
    runtime().block_on(async {
        let base = serve(Router::new()).await;
        let desk = ControllerDesk::new(ApiClient::new(base).unwrap());
        assert!(desk.delete_node(&node("vault")).await.is_err());
    });
}

#[test]
fn an_unreachable_tailscale_is_a_bad_gateway() {
    runtime().block_on(async {
        let dead = BaseUrl::new(world::refused::url());
        let credentials = OAuthCredentials::new(ClientId::new("id"), ClientSecret::new("secret"));
        let allowed = TailnetTags::new(vec![TailnetTag::new("tag:app").unwrap()]);
        let api = TailscaleApi::with_base(dead, credentials)
            .unwrap()
            .for_stack_nodes(allowed);
        let hub = world::loaded_hub("nodes-down", &OLD, MintLimits::standard()).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(serve_controller(
            listener,
            Peer(Some("tag:aegis-agent")),
            node_routes(api, hub.binding()),
        ));
        let answer = reqwest::Client::new()
            .delete(format!("{root}/v1/nodes/vault"))
            .send()
            .await
            .unwrap();
        let status = answer.status();
        let kind = problem_of(answer).await.kind();
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(kind, ProblemKind::TailnetUnavailable);
    });
}
