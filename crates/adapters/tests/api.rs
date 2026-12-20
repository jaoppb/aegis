//! The `/v1` API over a real socket, with a scripted `WhoIs` standing in for Tailscale.

#[path = "refused/mod.rs"]
pub mod refused;

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use aegis_application::{PeerAddress, WhoIs, WhoIsError};
use aegis_domain::PeerIdentity;

struct Scripted {
    answer: Result<PeerIdentity, WhoIsError>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Scripted {
    fn answering(answer: Result<PeerIdentity, WhoIsError>) -> Self {
        Self {
            answer,
            seen: Arc::default(),
        }
    }
}

impl WhoIs for Scripted {
    fn identify(
        &self,
        peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        let record = |mut seen: std::sync::MutexGuard<'_, Vec<String>>| seen.push(peer.to_string());
        self.seen.lock().into_iter().for_each(record);
        ready(self.answer.clone())
    }
}

#[cfg(test)]
mod cases {
    use super::{Scripted, refused};
    use aegis_adapters::BaseUrl;
    use aegis_adapters::api::{ApiClient, ClientError, serve};
    use aegis_api::version_1::{Health, PROBLEM_JSON, Problem, ProblemKind, Role};
    use aegis_application::{Reason, WhoIsError};
    use std::sync::Arc;

    use aegis_domain::{PeerIdentity, TailnetTag, TailnetTags};
    use reqwest::StatusCode;
    use tokio::net::TcpListener;

    fn tagged(names: &[&str]) -> Scripted {
        let tags = names.iter().map(|name| TailnetTag::new(*name).unwrap());
        Scripted::answering(Ok(PeerIdentity::new(tags.collect::<TailnetTags>())))
    }

    async fn call(role: Role, lookup: Scripted) -> Result<Health, ClientError> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = BaseUrl::new(format!("http://{}/", listener.local_addr().unwrap()));
        tokio::spawn(serve(listener, role, lookup));
        ApiClient::new(base).unwrap().health().await
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// Start a server with `role` that resolves every peer to `lookup`, and call its health
    /// endpoint.
    fn health_of(role: Role, lookup: Scripted) -> Result<Health, ClientError> {
        runtime().block_on(call(role, lookup))
    }

    fn status_of(result: Result<Health, ClientError>) -> StatusCode {
        match result {
            Err(ClientError::Refused(problem)) => StatusCode::from_u16(problem.status()).unwrap(),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn an_agent_answers_a_tagged_controller() {
        let health = health_of(Role::Agent, tagged(&["tag:aegis-controller"]));
        assert_eq!(health.unwrap(), Health::for_role(Role::Agent));
    }

    #[test]
    fn a_controller_answers_a_tagged_agent() {
        let health = health_of(Role::Controller, tagged(&["tag:aegis-agent"]));
        assert_eq!(health.unwrap(), Health::for_role(Role::Controller));
    }

    #[test]
    fn an_agent_rejects_an_untagged_node() {
        let status = status_of(health_of(Role::Agent, tagged(&[])));
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[test]
    fn an_agent_rejects_another_agent() {
        let status = status_of(health_of(Role::Agent, tagged(&["tag:aegis-agent"])));
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[test]
    fn a_controller_rejects_another_controller() {
        let wrong = tagged(&["tag:aegis-controller"]);
        let status = status_of(health_of(Role::Controller, wrong));
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[test]
    fn an_unknown_address_is_forbidden() {
        let unknown = Scripted::answering(Err(WhoIsError::Unknown));
        let status = status_of(health_of(Role::Agent, unknown));
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[test]
    fn a_failed_lookup_fails_closed() {
        let failed = Scripted::answering(Err(WhoIsError::Unavailable(Reason::new(&"daemon down"))));
        let status = status_of(health_of(Role::Agent, failed));
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }

    async fn peers_seen_by_whois() -> (Vec<String>, u16) {
        let lookup = tagged(&["tag:aegis-controller"]);
        let seen = Arc::clone(&lookup.seen);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = BaseUrl::new(format!("http://127.0.0.1:{port}"));
        tokio::spawn(serve(listener, Role::Agent, lookup));
        ApiClient::new(base).unwrap().health().await.unwrap();
        let recorded = seen.lock().unwrap().clone();
        (recorded, port)
    }

    #[test]
    fn whois_receives_the_tcp_source_address_of_the_caller() {
        let (peers, port) = runtime().block_on(peers_seen_by_whois());
        assert_eq!(peers.len(), 1);
        let address: std::net::SocketAddr = peers[0].parse().unwrap();
        assert!(address.ip().is_loopback());
        assert_ne!(address.port(), port);
    }

    async fn status_of_get(path: &str) -> StatusCode {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}{path}", listener.local_addr().unwrap());
        tokio::spawn(serve(listener, Role::Agent, tagged(&[])));
        let provider = rustls::crypto::ring::default_provider();
        drop(provider.install_default());
        reqwest::get(url).await.unwrap().status()
    }

    /// Nextest runs every test in a fresh process, so nothing has installed the TLS provider yet:
    /// the client must install it itself.
    #[test]
    fn the_api_client_builds_in_a_fresh_process() {
        let client = ApiClient::new(BaseUrl::new(refused::url()));
        assert!(client.is_ok());
    }

    #[test]
    fn a_denied_peer_gets_no_answer_on_any_path() {
        let unknown = runtime().block_on(status_of_get("/v1/other"));
        assert_eq!(unknown, StatusCode::FORBIDDEN);
    }

    /// What a refusal looked like on the wire.
    struct Refused {
        status: StatusCode,
        media: String,
        problem: Problem,
    }

    /// The refusal of an agent's server, which resolves every peer to `lookup`, of `call`.
    async fn refusal_of(call: Call, lookup: Scripted) -> Refused {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}{}", listener.local_addr().unwrap(), call.path);
        tokio::spawn(serve(listener, Role::Agent, lookup));
        drop(rustls::crypto::ring::default_provider().install_default());
        let client = reqwest::Client::new();
        let response = client.request(call.method, url).send().await.unwrap();
        let media = response.headers()[reqwest::header::CONTENT_TYPE].to_str();
        Refused {
            status: response.status(),
            media: media.unwrap().to_owned(),
            problem: response.json().await.unwrap(),
        }
    }

    /// A method on a path.
    struct Call {
        method: reqwest::Method,
        path: &'static str,
    }

    fn get(path: &'static str) -> Call {
        let method = reqwest::Method::GET;
        Call { method, path }
    }

    fn refused_with(call: Call, lookup: Scripted) -> Refused {
        runtime().block_on(refusal_of(call, lookup))
    }

    #[test]
    fn the_guard_refuses_with_a_problem_body() {
        let refused = refused_with(get("/v1/health"), tagged(&[]));
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
        assert_eq!(refused.media, PROBLEM_JSON);
        assert_eq!(refused.problem.kind(), ProblemKind::NotAdmitted);
        assert_eq!(refused.problem.status(), 403);
        assert_eq!(refused.problem.title(), "Forbidden");
    }

    #[test]
    fn a_peer_admitted_nowhere_gets_the_guards_refusal_on_a_path_no_route_has() {
        let untagged = refused_with(get("/v1/other"), tagged(&[]));
        assert_eq!(untagged.problem.kind(), ProblemKind::NotAdmitted);
        let unknown = Scripted::answering(Err(WhoIsError::Unknown));
        let unresolved = refused_with(get("/v1/other"), unknown);
        assert_eq!(unresolved.status, StatusCode::FORBIDDEN);
        assert_eq!(unresolved.problem.kind(), ProblemKind::NotAdmitted);
    }

    #[test]
    fn a_failed_lookup_is_a_problem_that_does_not_say_what_the_lookup_printed() {
        let failed = Scripted::answering(Err(WhoIsError::Unavailable(Reason::new(&"daemon down"))));
        let refused = refused_with(get("/v1/health"), failed);
        assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(refused.media, PROBLEM_JSON);
        assert_eq!(refused.problem.kind(), ProblemKind::IdentityUnavailable);
        assert!(!refused.problem.detail().contains("daemon down"));
    }

    #[test]
    fn an_admitted_peer_gets_a_problem_for_a_path_no_route_has() {
        let refused = refused_with(get("/v1/other"), tagged(&["tag:aegis-controller"]));
        assert_eq!(refused.status, StatusCode::NOT_FOUND);
        assert_eq!(refused.media, PROBLEM_JSON);
        assert_eq!(refused.problem.kind(), ProblemKind::NoSuchRoute);
    }

    #[test]
    fn an_admitted_peer_gets_a_problem_for_a_method_the_route_does_not_take() {
        let method = reqwest::Method::POST;
        let path = "/v1/health";
        let refused = refused_with(Call { method, path }, tagged(&["tag:aegis-controller"]));
        assert_eq!(refused.status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(refused.media, PROBLEM_JSON);
        assert_eq!(refused.problem.kind(), ProblemKind::MethodNotAllowed);
    }

    #[test]
    fn a_peer_admitted_nowhere_gets_the_guards_refusal_for_a_wrong_method_too() {
        let method = reqwest::Method::POST;
        let path = "/v1/health";
        let refused = refused_with(Call { method, path }, tagged(&[]));
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
        assert_eq!(refused.problem.kind(), ProblemKind::NotAdmitted);
    }
}
