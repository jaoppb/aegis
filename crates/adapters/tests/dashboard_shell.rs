//! The dashboard shell a controller serves beside `/v1`, over a real socket.

use std::future::{Future, ready};

use aegis_adapters::api::{EmbeddedFile, Operated, Routes, Shell, serve_controller_for};
use aegis_api::version_1::{PROBLEM_JSON, Problem, ProblemKind};
use aegis_application::{OwnNameSource, OwnNames, OwnNamesError, PeerAddress, WhoIs, WhoIsError};
use aegis_domain::{Login, Logins, PeerIdentity, TailnetTag, TailnetTags};
use axum::Router;
use axum::routing::get;
use reqwest::header::HeaderMap;
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[cfg(test)]
const OWN_NAME: &str = "ctl.tail1234.ts.net";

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
/// The controller's own names.
struct Names;

#[cfg(test)]
impl OwnNameSource for Names {
    fn read(&self) -> impl Future<Output = Result<OwnNames, OwnNamesError>> + Send {
        ready(Ok(OwnNames::of_node(
            Some("ctl.tail1234.ts.net."),
            ["100.64.0.7"],
        )))
    }
}

#[cfg(test)]
fn operator() -> PeerIdentity {
    PeerIdentity::default().with_login(Login::new("ada@example.com").unwrap())
}

#[cfg(test)]
fn stranger() -> PeerIdentity {
    PeerIdentity::default().with_login(Login::new("eve@example.com").unwrap())
}

#[cfg(test)]
fn agent() -> PeerIdentity {
    let tag = TailnetTag::new("tag:aegis-agent").unwrap();
    PeerIdentity::new(std::iter::once(tag).collect::<TailnetTags>())
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
/// The fixture files, embedded as the controller embeds the built dashboard.
const FIXTURE: &[EmbeddedFile] = &[
    EmbeddedFile::new("index.html", include_bytes!("fixtures/shell/index.html")),
    EmbeddedFile::new(
        "placeholder.css",
        include_bytes!("fixtures/shell/placeholder.css"),
    ),
    EmbeddedFile::new(
        "assets/app.js",
        include_bytes!("fixtures/shell/assets/app.js"),
    ),
    EmbeddedFile::new(
        "assets/data.xyz",
        include_bytes!("fixtures/shell/assets/data.xyz"),
    ),
];

#[cfg(test)]
/// A served controller: its address and a client.
struct Served {
    address: String,
    client: Client,
}

#[cfg(test)]
/// What a request was answered with.
struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

#[cfg(test)]
impl Answer {
    fn header(&self, name: &str) -> &str {
        self.headers[name].to_str().unwrap()
    }

    fn kind(&self) -> ProblemKind {
        assert_eq!(self.header("content-type"), PROBLEM_JSON);
        serde_json::from_str::<Problem>(&self.body).unwrap().kind()
    }
}

#[cfg(test)]
/// Serve a controller whose every peer is `identity`, with the dashboard when `shell` says so.
async fn serve(identity: PeerIdentity, shell: Option<Shell>) -> Served {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let operators = Logins::parse_list("ada@example.com").unwrap();
    let routes = Routes::default()
        .operators(Router::new().route("/v1/probe", get(|| async { "ok" })))
        .either(Router::new().route("/v1/either", get(|| async { "ok" })));
    let routes = match shell {
        Some(shell) => routes.shell(shell),
        None => routes,
    };
    let callers = Operated::new(Peer(identity), operators, Names);
    tokio::spawn(serve_controller_for(listener, callers, routes));
    // Nextest runs every test in a fresh process, so the TLS provider `reqwest` needs is not
    // installed yet.
    drop(rustls::crypto::ring::default_provider().install_default());
    Served {
        address,
        client: Client::new(),
    }
}

#[cfg(test)]
async fn with_shell(identity: PeerIdentity) -> Served {
    serve(identity, Shell::embedded(FIXTURE)).await
}

#[cfg(test)]
impl Served {
    /// Send `method` to `path` under the controller's own name.
    async fn send(&self, method: Method, path: &str) -> Answer {
        let request = self.client.request(method, self.url(path));
        self.answer(request.header("host", OWN_NAME)).await
    }

    /// `GET` `path` under the `host` header.
    async fn get_under(&self, path: &str, host: &str) -> Answer {
        let request = self.client.get(self.url(path));
        self.answer(request.header("host", host)).await
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    async fn answer(&self, request: RequestBuilder) -> Answer {
        let answer = request.send().await.unwrap();
        let status = answer.status();
        let headers = answer.headers().clone();
        let body = answer.text().await.unwrap();
        Answer {
            status,
            headers,
            body,
        }
    }

    async fn get(&self, path: &str) -> Answer {
        self.send(Method::GET, path).await
    }

    /// The status of a `GET` of `path` sent as it is, so no client normalizes it first.
    async fn raw_status(&self, path: &str) -> u16 {
        let mut stream = TcpStream::connect(&self.address).await.unwrap();
        let request =
            format!("GET {path} HTTP/1.1\r\nhost: {OWN_NAME}\r\nconnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        let status = answer.split(' ').nth(1).unwrap();
        status.parse().unwrap()
    }
}

#[cfg(test)]
/// The statuses of `GET /` and `GET /v1/probe` for a peer that is `identity`.
async fn shell_and_probe(identity: PeerIdentity) -> [StatusCode; 2] {
    let served = with_shell(identity).await;
    [
        served.get("/").await.status,
        served.get("/v1/probe").await.status,
    ]
}

#[cfg(test)]
/// The status and media type each of `paths` is answered with under `method`.
async fn media_of(served: &Served, method: Method, paths: &[&str]) -> Vec<String> {
    let mut answers = Vec::new();
    for path in paths {
        let answer = served.send(method.clone(), path).await;
        answers.push(format!(
            "{} {}",
            answer.status.as_u16(),
            answer.header("content-type")
        ));
    }
    answers
}

#[test]
fn an_operator_gets_the_index_with_the_headers_of_the_shell() {
    block_on(async {
        let served = with_shell(operator()).await;
        let answer = served.get("/").await;
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.body, "<!doctype html><title>Aegis</title>\n");
        assert_eq!(answer.header("content-type"), "text/html; charset=utf-8");
        assert_eq!(answer.header("cache-control"), "no-cache");
        assert_eq!(answer.header("x-content-type-options"), "nosniff");
        assert_eq!(answer.header("referrer-policy"), "no-referrer");
        let policy = answer.header("content-security-policy");
        assert!(policy.starts_with("default-src 'self';"));
        assert!(policy.contains("frame-ancestors 'none'"));
    });
}

#[test]
fn any_peer_gets_the_shell_before_the_role_and_host_checks() {
    block_on(async {
        let refused = [StatusCode::OK, StatusCode::FORBIDDEN];
        assert_eq!(shell_and_probe(stranger()).await, refused);
        assert_eq!(shell_and_probe(agent()).await, refused);
        let served = with_shell(operator()).await;
        let foreign = served.get_under("/", "evil.example").await;
        assert_eq!(foreign.status, StatusCode::OK);
        let probe = served.get_under("/v1/probe", "evil.example").await;
        assert_eq!(probe.status, StatusCode::MISDIRECTED_REQUEST);
    });
}

#[test]
fn an_asset_is_served_with_its_type_and_cached_for_good() {
    block_on(async {
        let served = with_shell(operator()).await;
        let script = served.get("/assets/app.js").await;
        assert_eq!(script.status, StatusCode::OK);
        assert_eq!(
            script.header("content-type"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            script.header("cache-control"),
            "public, max-age=31536000, immutable"
        );
        let opaque = served.get("/assets/data.xyz").await;
        assert_eq!(opaque.header("content-type"), "application/octet-stream");
        let head = served.send(Method::HEAD, "/assets/app.js").await;
        assert_eq!(head.status, StatusCode::OK);
        assert_eq!(head.body, "");
    });
}

#[test]
fn a_top_level_file_has_its_own_route() {
    block_on(async {
        let served = with_shell(operator()).await;
        let style = served.get("/placeholder.css").await;
        assert_eq!(style.status, StatusCode::OK);
        assert_eq!(style.header("content-type"), "text/css; charset=utf-8");
        assert_eq!(style.header("cache-control"), "no-cache");
    });
}

#[test]
fn a_missing_asset_is_a_problem_not_found() {
    block_on(async {
        let served = with_shell(operator()).await;
        let missing = served.get("/assets/missing.js").await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND);
        assert_eq!(missing.kind(), ProblemKind::NoSuchRoute);
    });
}

#[test]
fn every_client_route_serves_the_index_dots_included() {
    block_on(async {
        let served = with_shell(operator()).await;
        let paths = [
            "/hosts",
            "/hosts/node.lan",
            "/hosts/node.lan/stacks/my.app",
            "/events",
            "/sync",
        ];
        let media = media_of(&served, Method::GET, &paths).await;
        assert!(
            media
                .iter()
                .all(|each| each == "200 text/html; charset=utf-8")
        );
    });
}

#[test]
fn a_path_that_climbs_or_is_empty_is_not_found() {
    block_on(async {
        let served = with_shell(operator()).await;
        assert_eq!(served.raw_status("/assets/%2e%2e/index.html").await, 404);
        assert_eq!(served.raw_status("/assets/../index.html").await, 404);
        assert_eq!(served.raw_status("//x").await, 404);
        assert_eq!(served.raw_status("/assets/%ff").await, 400);
    });
}

#[test]
fn another_method_on_the_shell_is_a_problem_method_not_allowed() {
    block_on(async {
        let served = with_shell(operator()).await;
        let paths = ["/", "/placeholder.css", "/assets/app.js"];
        let media = media_of(&served, Method::POST, &paths).await;
        let refused = format!("405 {PROBLEM_JSON}");
        assert!(media.iter().all(|each| *each == refused));
        let answer = served.send(Method::POST, "/").await;
        assert_eq!(answer.kind(), ProblemKind::MethodNotAllowed);
    });
}

#[test]
fn an_unknown_v1_path_keeps_its_answer_beside_the_shell() {
    block_on(async {
        let agent = with_shell(agent()).await;
        let unknown = agent.get("/v1/x").await;
        assert_eq!(unknown.status, StatusCode::NOT_FOUND);
        assert_eq!(unknown.kind(), ProblemKind::NoSuchRoute);
        let operator = with_shell(operator()).await;
        let posted = operator.send(Method::POST, "/v1/x").await;
        assert_eq!(posted.status, StatusCode::NOT_FOUND);
        assert_eq!(posted.kind(), ProblemKind::NoSuchRoute);
        let either = operator.get("/v1/either").await;
        assert_eq!(either.header("x-content-type-options"), "nosniff");
    });
}

#[test]
fn without_a_shell_the_root_is_no_route() {
    block_on(async {
        let served = serve(operator(), None).await;
        let root = served.get("/").await;
        assert_eq!(root.status, StatusCode::NOT_FOUND);
        assert_eq!(root.kind(), ProblemKind::NoSuchRoute);
        assert_eq!(root.header("x-content-type-options"), "nosniff");
    });
}
