//! The `Host` and `Origin` checks of an operator's request, over a real socket.

use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use aegis_adapters::api::{Operated, Routes, serve_controller_for};
use aegis_api::version_1::{PROBLEM_JSON, Problem, ProblemKind};
use aegis_application::{
    OwnNameSource, OwnNames, OwnNamesError, PeerAddress, Reason, WhoIs, WhoIsError,
};
use aegis_domain::{Login, Logins, PeerIdentity, TailnetTag, TailnetTags};
use axum::Router;
use axum::routing::{get, post};
use reqwest::{Client, Method, StatusCode};
use tokio::net::TcpListener;

#[cfg(test)]
const AGENT_TAG: &str = "tag:aegis-agent";

#[cfg(test)]
/// Resolves every peer to one identity.
struct Peer(PeerIdentity);

#[cfg(test)]
impl WhoIs for Peer {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        ready(Ok(self.0.clone()))
    }
}

#[cfg(test)]
/// Own names that can be switched off, counting the readings.
#[derive(Clone)]
struct Names {
    down: Arc<AtomicBool>,
    reads: Arc<AtomicUsize>,
}

#[cfg(test)]
impl OwnNameSource for Names {
    fn read(&self) -> impl Future<Output = Result<OwnNames, OwnNamesError>> + Send {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let down = self.down.load(Ordering::SeqCst);
        let names = OwnNames::of_node(
            Some("ctl.tail1234.ts.net."),
            ["100.64.0.7", "fd7a:115c:a1e0::7"],
        );
        let failure = OwnNamesError::Unavailable(Reason::new(&"secret text"));
        ready(down.then_some(failure).map_or(Ok(names), Err))
    }
}

/// A method and a path.
#[cfg(test)]
struct Route(Method, &'static str);

#[cfg(test)]
struct Served {
    url: String,
    names: Names,
    client: Client,
}

#[cfg(test)]
/// Nextest runs every test in a fresh process, so the TLS provider `reqwest` needs is not
/// installed yet.
fn client() -> Client {
    drop(rustls::crypto::ring::default_provider().install_default());
    Client::new()
}

#[cfg(test)]
fn operator() -> PeerIdentity {
    PeerIdentity::default().with_login(Login::new("ada@example.com").unwrap())
}

#[cfg(test)]
fn agent() -> PeerIdentity {
    let tag = TailnetTag::new(AGENT_TAG).unwrap();
    PeerIdentity::new(std::iter::once(tag).collect::<TailnetTags>())
}

#[cfg(test)]
async fn serve(identity: PeerIdentity) -> Served {
    let names = Names {
        down: Arc::default(),
        reads: Arc::default(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let operators = Logins::parse_list("ada@example.com").unwrap();
    let routes = Routes::default()
        .operators(Router::new().route("/v1/probe", get(|| async { "ok" })))
        .operators(Router::new().route("/v1/restorations", post(|| async { "ok" })))
        .either(Router::new().route("/v1/either", get(|| async { "ok" })));
    let callers = Operated::new(Peer(identity), operators, names.clone());
    tokio::spawn(serve_controller_for(listener, callers, routes));
    Served {
        url,
        names,
        client: client(),
    }
}

#[cfg(test)]
impl Served {
    async fn send(&self, route: Route, headers: &[(&str, &str)]) -> Response {
        let request = self
            .client
            .request(route.0, format!("{}{}", self.url, route.1));
        let request = headers
            .iter()
            .fold(request, |each, (name, value)| each.header(*name, *value));
        let answer = request.send().await.unwrap();
        let status = answer.status();
        let media = answer.headers()["content-type"]
            .to_str()
            .unwrap()
            .to_owned();
        let body = answer.text().await.unwrap();
        Response {
            status,
            media,
            body,
        }
    }
}

#[cfg(test)]
struct Response {
    status: StatusCode,
    media: String,
    body: String,
}

#[cfg(test)]
impl Response {
    fn kind(&self) -> ProblemKind {
        assert_eq!(self.media, PROBLEM_JSON);
        serde_json::from_str::<Problem>(&self.body).unwrap().kind()
    }
}

#[cfg(test)]
/// The statuses of `GET /v1/probe` under each of `hosts`.
async fn statuses_under(served: &Served, hosts: &[&str]) -> Vec<StatusCode> {
    let mut statuses = Vec::new();
    for host in hosts {
        let answer = served
            .send(Route(Method::GET, "/v1/probe"), &[("host", host)])
            .await;
        statuses.push(answer.status);
    }
    statuses
}

#[test]
fn an_operator_under_a_foreign_absent_or_look_alike_host_is_misdirected() {
    block_on(async {
        let served = serve(operator()).await;
        let hosts = [
            "evil.example",
            "ctl.tail1234.ts.net.evil.example",
            "100.64.0.8",
            "",
        ];
        let statuses = statuses_under(&served, &hosts).await;
        assert!(
            statuses
                .iter()
                .all(|status| *status == StatusCode::MISDIRECTED_REQUEST)
        );
        let answer = served
            .send(Route(Method::GET, "/v1/probe"), &[("host", "evil.example")])
            .await;
        assert_eq!(answer.kind(), ProblemKind::Misdirected);
        assert!(!answer.body.contains("evil.example"));
        assert!(!answer.body.contains("tail1234"));
    });
}

#[test]
fn an_operator_under_a_name_of_the_controller_passes() {
    block_on(async {
        let served = serve(operator()).await;
        let hosts = [
            "ctl.tail1234.ts.net",
            "CTL",
            "ctl.tail1234.ts.net.:7480",
            "100.64.0.7",
            "100.64.0.7:7480",
            "[fd7a:115c:a1e0::7]:7480",
        ];
        let statuses = statuses_under(&served, &hosts).await;
        assert!(statuses.iter().all(|status| *status == StatusCode::OK));
    });
}

#[test]
fn an_agent_passes_under_any_host() {
    block_on(async {
        let served = serve(agent()).await;
        let answer = served
            .send(
                Route(Method::GET, "/v1/either"),
                &[("host", "evil.example")],
            )
            .await;
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(served.names.reads.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn a_failed_reading_is_unavailable_and_the_next_request_reads_again() {
    block_on(async {
        let served = serve(operator()).await;
        served.names.down.store(true, Ordering::SeqCst);
        let host = [("host", "ctl")];
        let failed = served.send(Route(Method::GET, "/v1/probe"), &host).await;
        assert_eq!(failed.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(failed.kind(), ProblemKind::OwnNameUnavailable);
        assert!(!failed.body.contains("secret"));
        served.names.down.store(false, Ordering::SeqCst);
        let after = served.send(Route(Method::GET, "/v1/probe"), &host).await;
        assert_eq!(after.status, StatusCode::OK);
        assert_eq!(served.names.reads.load(Ordering::SeqCst), 2);
    });
}

#[test]
fn a_cross_origin_unsafe_request_is_refused_and_a_missing_origin_passes() {
    block_on(async {
        let served = serve(operator()).await;
        let path = "/v1/restorations";
        let foreign = [("host", "ctl:7480"), ("origin", "http://evil.example")];
        let answer = served.send(Route(Method::POST, path), &foreign).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
        assert_eq!(answer.kind(), ProblemKind::ForeignOrigin);
        let null = [("host", "ctl:7480"), ("origin", "null")];
        let answer = served.send(Route(Method::DELETE, path), &null).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
        let plain = [
            ("host", "ctl:7480"),
            ("origin", "http://evil.example"),
            ("content-type", "text/plain"),
        ];
        let relay = served.send(Route(Method::POST, path), &plain).await;
        assert_eq!(relay.status, StatusCode::FORBIDDEN);
        let none = [("host", "ctl:7480")];
        let passed = served.send(Route(Method::POST, path), &none).await;
        assert_eq!(passed.status, StatusCode::OK);
    });
}

#[test]
fn the_origin_of_the_controller_itself_passes_and_a_safe_method_ignores_it() {
    block_on(async {
        let served = serve(operator()).await;
        let same = [("host", "ctl:7480"), ("origin", "http://CTL:7480")];
        let post = served
            .send(Route(Method::POST, "/v1/restorations"), &same)
            .await;
        assert_eq!(post.status, StatusCode::OK);
        let foreign = [("host", "ctl"), ("origin", "http://evil.example")];
        let read = served.send(Route(Method::GET, "/v1/probe"), &foreign).await;
        assert_eq!(read.status, StatusCode::OK);
    });
}

#[cfg(test)]
fn block_on<Work: std::future::Future>(work: Work) -> Work::Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(work)
}
