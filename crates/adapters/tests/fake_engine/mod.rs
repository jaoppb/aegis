//! A fake Docker Engine API on a unix socket.
//!
//! An HTTP server answers what the test tells it to and records every request. It runs on a thread of its own, so it serves whatever runtime the
//! test blocks on, or none.

#![cfg(test)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, header};
use axum::response::Response;
use serde_json::{Value, json};

use crate::temp_root::TempRoot;

/// One request the fake received.
#[derive(Debug, Clone)]
pub struct Received {
    /// The HTTP method.
    pub method: String,
    /// The path without the API version.
    pub path: String,
    /// The percent-decoded query.
    pub query: String,
    /// The JSON body, or null.
    pub body: Value,
}

impl Received {
    /// `METHOD path?query`.
    ///
    /// # Panics
    ///
    /// When the test harness cannot serve or a test misuses it.
    #[must_use]
    pub fn line(&self) -> String {
        format!("{} {}?{}", self.method, self.path, self.query)
    }

    /// The segments of the path.
    #[must_use]
    pub fn segments(&self) -> Vec<&str> {
        self.path
            .split('/')
            .filter(|each| !each.is_empty())
            .collect()
    }
}

/// What the fake answers.
#[derive(Debug, Clone)]
pub enum Reply {
    /// A status with a JSON body.
    Json(u16, Value),
    /// A log stream holding one `stderr` frame.
    Stderr(String),
    /// The hijacked connection of a started exec, closed at once.
    Attached,
    /// No answer at all.
    Silence,
}

impl Reply {
    /// `200` with `body`.
    #[must_use]
    pub fn found(body: Value) -> Self {
        Self::Json(200, body)
    }

    /// An error answer of status `code`.
    #[must_use]
    pub fn status(code: u16, message: &str) -> Self {
        Self::Json(code, json!({ "message": message }))
    }

    /// `204`.
    #[must_use]
    pub fn empty() -> Self {
        Self::Json(204, Value::Null)
    }
}

type Handler = dyn Fn(&Received) -> Reply + Send + Sync;

#[derive(Clone)]
struct Served {
    handler: Arc<Handler>,
    received: Arc<Mutex<Vec<Received>>>,
}

/// A running fake engine; its socket is removed when it is dropped.
#[derive(Debug)]
pub struct FakeEngine {
    socket: TempRoot,
    received: Arc<Mutex<Vec<Received>>>,
}

impl FakeEngine {
    /// Serve `handler` on a socket named after `label`.
    ///
    /// # Panics
    ///
    /// When the test harness cannot serve or a test misuses it.
    pub fn start<Answering>(label: &str, handler: Answering) -> Self
    where
        Answering: Fn(&Received) -> Reply + Send + Sync + 'static,
    {
        let socket = TempRoot::new(&format!("e-{label}"));
        let listener = std::os::unix::net::UnixListener::bind(&*socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let received: Arc<Mutex<Vec<Received>>> = Arc::default();
        let served = Served {
            handler: Arc::new(handler),
            received: Arc::clone(&received),
        };
        std::thread::spawn(move || serve(listener, served));
        Self { socket, received }
    }

    /// A daemon that lists and describes `containers` and knows nothing else.
    ///
    /// # Panics
    ///
    /// When the test harness cannot serve or a test misuses it.
    #[must_use]
    pub fn running(label: &str, containers: Vec<Value>) -> Self {
        Self::start(label, move |call| answered(call, &containers))
    }

    /// Where it listens.
    ///
    /// # Panics
    ///
    /// When the test harness cannot serve or a test misuses it.
    #[must_use]
    pub fn socket(&self) -> PathBuf {
        PathBuf::from(&self.socket)
    }

    /// Every request but the version handshake, in order.
    ///
    /// # Panics
    ///
    /// When the test harness cannot serve or a test misuses it.
    #[must_use]
    pub fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }

    /// [`Received::line`] of every request.
    ///
    /// # Panics
    ///
    /// When the test harness cannot serve or a test misuses it.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.received().iter().map(Received::line).collect()
    }

    /// Every request as one text, bodies included.
    ///
    /// # Panics
    ///
    /// When the test harness cannot serve or a test misuses it.
    #[must_use]
    pub fn log(&self) -> String {
        let received = self.received();
        let each = received
            .iter()
            .map(|call| format!("{} {}", call.line(), call.body));
        each.collect::<Vec<_>>().join("\n")
    }
}

fn serve(listener: std::os::unix::net::UnixListener, served: Served) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let listener = tokio::net::UnixListener::from_std(listener).unwrap();
        let router = axum::Router::new().fallback(answer).with_state(served);
        axum::serve(listener, router).await.unwrap();
    });
}

/// `path` without its leading `/v1.47`.
fn unversioned(path: &str) -> &str {
    let rest = path.strip_prefix("/v1.");
    let after = rest.and_then(|rest| rest.find('/').and_then(|slash| rest.get(slash..)));
    after.unwrap_or(path)
}

fn decoded(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes().iter().copied();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'+' => b' ',
            b'%' => escaped(&mut rest),
            other => other,
        });
    }
    String::from_utf8(bytes).unwrap()
}

fn escaped(rest: &mut impl Iterator<Item = u8>) -> u8 {
    let digits = [rest.next().unwrap(), rest.next().unwrap()];
    u8::from_str_radix(std::str::from_utf8(&digits).unwrap(), 16).unwrap()
}

async fn answer(State(served): State<Served>, request: Request) -> Response {
    let method: Method = request.method().clone();
    let path = decoded(unversioned(request.uri().path()));
    let query = decoded(request.uri().query().unwrap_or_default());
    let body = axum::body::to_bytes(request.into_body(), usize::MAX)
        .await
        .unwrap();
    if path == "/version" {
        return json_response(200, &json!({ "ApiVersion": "1.47" }));
    }
    let call = Received {
        method: method.to_string(),
        path,
        query,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    };
    served.received.lock().unwrap().push(call.clone());
    respond((served.handler)(&call)).await
}

async fn respond(reply: Reply) -> Response {
    match reply {
        Reply::Json(code, body) => json_response(code, &body),
        Reply::Stderr(text) => stream_response(&text),
        Reply::Attached => attached_response(),
        Reply::Silence => std::future::pending::<Response>().await,
    }
}

fn json_response(code: u16, body: &Value) -> Response {
    let text = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    Response::builder()
        .status(StatusCode::from_u16(code).unwrap())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(text))
        .unwrap()
}

/// The multiplexed stream of one `stderr` frame: the stream, three zeros, the length, the bytes.
fn stream_response(text: &str) -> Response {
    let mut frame = vec![2, 0, 0, 0];
    frame.extend(u32::try_from(text.len()).unwrap().to_be_bytes());
    frame.extend(text.as_bytes());
    Response::builder()
        .header(
            header::CONTENT_TYPE,
            "application/vnd.docker.multiplexed-stream",
        )
        .body(Body::from(Bytes::from(frame)))
        .unwrap()
}

fn attached_response() -> Response {
    Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "tcp")
        .header(
            header::CONTENT_TYPE,
            "application/vnd.docker.multiplexed-stream",
        )
        .body(Body::empty())
        .unwrap()
}

/// A running container as `inspect` describes it: its identifier and service, with the rest of
/// the description, its status included, merged from `more`.
///
/// # Panics
///
/// When the test harness cannot serve or a test misuses it.
#[must_use]
pub fn container(identifier: &str, service: &str, more: &Value) -> Value {
    let mut described = json!({
        "Id": identifier,
        "Config": { "Image": "", "Labels": { "com.docker.compose.service": service } },
        "State": { "Status": "running", "ExitCode": 0 },
        "HostConfig": {},
    });
    merge(&mut described, more);
    described
}

fn merge(into: &mut Value, from: &Value) {
    let Value::Object(fields) = from else {
        *into = from.clone();
        return;
    };
    for (name, value) in fields {
        merge(&mut into[name.as_str()], value);
    }
}

fn answered(call: &Received, containers: &[Value]) -> Reply {
    containers_reply(call, containers).unwrap_or_else(|| Reply::status(404, "unknown"))
}

/// The answers of a daemon that runs `containers`: `list` answers all of their ids, and inspecting
/// one answers its description. `None` for any other request.
///
/// # Panics
///
/// When the test harness cannot serve or a test misuses it.
#[must_use]
pub fn containers_reply(call: &Received, containers: &[Value]) -> Option<Reply> {
    match (call.method.as_str(), call.segments().as_slice()) {
        ("GET", ["containers", "json"]) => Some(Reply::found(listing(containers))),
        ("GET", ["containers", identifier, "json"]) => Some(described(identifier, containers)),
        _ => None,
    }
}

fn listing(containers: &[Value]) -> Value {
    let each = containers
        .iter()
        .map(|container| json!({ "Id": container["Id"], "Labels": container["Config"]["Labels"] }));
    Value::Array(each.collect())
}

fn described(identifier: &str, containers: &[Value]) -> Reply {
    let found = containers.iter().find(|each| each["Id"] == identifier);
    found.map_or_else(
        || Reply::status(404, "no such container"),
        |container| Reply::found(container.clone()),
    )
}

/// The `filters` of a list request as a map.
///
/// # Panics
///
/// When the test harness cannot serve or a test misuses it.
#[must_use]
pub fn filters(call: &Received) -> HashMap<String, Vec<String>> {
    let found = call.query.split('&').find_map(|each| {
        each.strip_prefix("filters=")
            .map(|text| serde_json::from_str(text).unwrap())
    });
    found.unwrap_or_default()
}

/// The answers of a daemon that runs a throw-away container ending with `code`, after writing
/// `stderr`. `None` for any other request.
///
/// # Panics
///
/// When the test harness cannot serve or a test misuses it.
#[must_use]
pub fn throwaway_reply(call: &Received, code: i64, stderr: &str) -> Option<Reply> {
    match (call.method.as_str(), call.segments().as_slice()) {
        ("POST", ["containers", "create"]) => {
            Some(Reply::Json(201, json!({ "Id": "tmp1", "Warnings": [] })))
        }
        ("POST", ["containers", "tmp1", "start"]) | ("DELETE", ["containers", "tmp1"]) => {
            Some(Reply::empty())
        }
        ("POST", ["containers", "tmp1", "wait"]) => {
            Some(Reply::found(json!({ "StatusCode": code })))
        }
        ("GET", ["containers", "tmp1", "logs"]) => Some(Reply::Stderr(stderr.to_owned())),
        _ => None,
    }
}
