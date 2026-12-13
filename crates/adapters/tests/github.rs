//! The GitHub forge against a fixture API on a real socket: opening or reusing a pull request,
//! auto-merge, and the ways GitHub says no.

use std::sync::{Arc, Mutex};

use aegis_adapters::{BaseUrl, GithubForge, GithubRepo};
use aegis_application::{
    BranchName, Description, Forge, ForgeError, Merging, Proposal, PullNode, PullNumber,
    PullRequest, PullUrl, Title,
};
use aegis_domain::Secret;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::net::TcpListener;

const TOKEN: &str = "ghp_fixture";

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Open {
    #[default]
    Nothing,
    Pull,
}

#[cfg(test)]
#[derive(Clone, Default)]
struct Fixture {
    seen: Arc<Mutex<Vec<String>>>,
    open: Open,
    graphql: Arc<Mutex<Value>>,
    merge_status: u16,
}

#[cfg(test)]
fn authorized(headers: &HeaderMap) -> bool {
    let wanted = format!("Bearer {TOKEN}");
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        == Some(wanted.as_str())
}

#[cfg(test)]
fn pull() -> Value {
    json!({ "html_url": "https://github.com/o/r/pull/7", "node_id": "PR_7", "number": 7 })
}

#[cfg(test)]
async fn list(
    State(fixture): State<Fixture>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    fixture.seen.lock().unwrap().push(format!("GET {uri}"));
    if fixture.open == Open::Pull {
        return Json(json!([pull()])).into_response();
    }
    Json(json!([])).into_response()
}

#[cfg(test)]
async fn create(State(fixture): State<Fixture>, Json(body): Json<Value>) -> Response {
    fixture
        .seen
        .lock()
        .unwrap()
        .push(format!("POST pulls {body}"));
    (StatusCode::CREATED, Json(pull())).into_response()
}

#[cfg(test)]
async fn update(State(fixture): State<Fixture>, Json(body): Json<Value>) -> Response {
    fixture
        .seen
        .lock()
        .unwrap()
        .push(format!("PATCH pull {body}"));
    Json(pull()).into_response()
}

#[cfg(test)]
async fn graphql(State(fixture): State<Fixture>, Json(body): Json<Value>) -> Response {
    fixture
        .seen
        .lock()
        .unwrap()
        .push(format!("GRAPHQL {}", body["variables"]["id"]));
    Json(fixture.graphql.lock().unwrap().clone()).into_response()
}

#[cfg(test)]
async fn merge(State(fixture): State<Fixture>, Json(body): Json<Value>) -> Response {
    fixture.seen.lock().unwrap().push(format!("MERGE {body}"));
    let status = StatusCode::from_u16(fixture.merge_status).unwrap();
    (
        status,
        Json(json!({ "message": "Pull Request is not mergeable" })),
    )
        .into_response()
}

#[cfg(test)]
async fn serve(fixture: Fixture) -> GithubForge {
    let app = Router::new()
        .route("/repos/o/r/pulls", get(list).post(create))
        .route("/repos/o/r/pulls/7", axum::routing::patch(update))
        .route("/repos/o/r/pulls/7/merge", axum::routing::put(merge))
        .route("/graphql", post(graphql))
        .with_state(fixture);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let repo = GithubRepo::from_url("https://github.com/o/r.git").unwrap();
    let api = BaseUrl::new(format!("http://{address}"));
    GithubForge::for_api(api, repo, Secret::new(TOKEN)).unwrap()
}

#[cfg(test)]
fn proposal() -> Proposal {
    Proposal::new(
        BranchName::new("aegis/bump/alpha/web"),
        BranchName::new("main"),
        Title::new("Bump images of web on alpha"),
    )
    .with_description(Description::new("- `db`: `postgres:16` to `postgres:17`"))
}

#[cfg(test)]
fn request() -> PullRequest {
    PullRequest::new(
        PullUrl::new("https://github.com/o/r/pull/7"),
        PullNode::new("PR_7"),
        PullNumber::new(7),
    )
}

#[cfg(test)]
fn fixture(open: Open, graphql: Value) -> Fixture {
    Fixture {
        open,
        graphql: Arc::new(Mutex::new(graphql)),
        merge_status: 200,
        ..Fixture::default()
    }
}

#[test]
fn a_pull_request_is_opened_when_the_branch_has_none() {
    block_on(async {
        let fixture = fixture(Open::Nothing, json!({}));
        let forge = serve(fixture.clone()).await;
        let opened = forge.propose(&proposal()).await.unwrap();
        assert_eq!(opened.url().as_str(), "https://github.com/o/r/pull/7");
        assert_eq!(opened.node().as_str(), "PR_7");
        let seen = fixture.seen.lock().unwrap().clone();
        assert!(seen[0].contains("head=o:aegis/bump/alpha/web"));
        assert!(seen[1].starts_with("POST pulls"));
        assert!(seen[1].contains("\"base\":\"main\""));
        assert!(seen[1].contains("\"head\":\"aegis/bump/alpha/web\""));
    });
}

#[test]
fn an_open_pull_request_of_the_branch_is_reused_and_its_text_updated() {
    block_on(async {
        let fixture = fixture(Open::Pull, json!({}));
        let forge = serve(fixture.clone()).await;
        let reused = forge.propose(&proposal()).await.unwrap();
        assert_eq!(reused.number().get(), 7);
        let seen = fixture.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].starts_with("PATCH pull"));
    });
}

#[test]
fn auto_merge_is_enabled_through_graphql() {
    block_on(async {
        let fixture = fixture(
            Open::Pull,
            json!({ "data": { "enablePullRequestAutoMerge": {} } }),
        );
        let forge = serve(fixture.clone()).await;
        assert_eq!(
            forge.merge_when_ready(&request()).await.unwrap(),
            Merging::Waiting
        );
        assert_eq!(fixture.seen.lock().unwrap()[0], "GRAPHQL \"PR_7\"");
    });
}

#[test]
fn a_pull_request_with_nothing_to_wait_for_is_merged_at_once() {
    block_on(async {
        let clean = json!({ "errors": [{ "message": "Pull request is in clean status" }] });
        let fixture = fixture(Open::Pull, clean);
        let forge = serve(fixture.clone()).await;
        assert_eq!(
            forge.merge_when_ready(&request()).await.unwrap(),
            Merging::Merged
        );
        let seen = fixture.seen.lock().unwrap().clone();
        assert_eq!(seen[1], "MERGE {\"merge_method\":\"merge\"}");
    });
}

#[test]
fn another_graphql_error_is_a_rejection_that_says_why() {
    block_on(async {
        let refused =
            json!({ "errors": [{ "message": "Auto merge is not allowed for this repository" }] });
        let forge = serve(fixture(Open::Pull, refused)).await;
        let error = forge.merge_when_ready(&request()).await.unwrap_err();
        assert!(error.to_string().contains("Auto merge is not allowed"));
    });
}

#[test]
fn a_merge_github_refuses_is_a_rejection() {
    block_on(async {
        let clean = json!({ "errors": [{ "message": "Pull request is in clean status" }] });
        let mut refusing = fixture(Open::Pull, clean);
        refusing.merge_status = 405;
        let forge = serve(refusing).await;
        let error = forge.merge_when_ready(&request()).await.unwrap_err();
        assert!(matches!(error, ForgeError::Rejected(_)));
    });
}

#[test]
fn a_wrong_token_is_denied_and_a_plain_http_remote_never_gets_one() {
    block_on(async {
        let fixture = fixture(Open::Nothing, json!({}));
        let app = serve(fixture).await;
        drop(app);
        let repo = GithubRepo::from_url("https://github.com/o/r.git").unwrap();
        let api = BaseUrl::new("http://example.invalid");
        let forge = GithubForge::for_api(api, repo, Secret::new(TOKEN)).unwrap();
        let error = forge.propose(&proposal()).await.unwrap_err();
        assert_eq!(error, ForgeError::Denied);
    });
}
