//! The registry client against a fixture registry on a real socket: the bearer-token flow, paged
//! tag lists, digests and the ways a registry says no.

use aegis_adapters::OciRegistry;
use aegis_application::{Registry, RegistryError};
use aegis_domain::{Image, ImageRef, Selection, TagName, UpdateLevel, UpdateRule};
use axum::extract::{RawQuery, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use tokio::net::TcpListener;

const TOKEN: &str = "anonymous-token";
const DIGEST: &str = "sha256:0123456789abcdef";

/// Whether the fixture registry asks for a token before it answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Open,
    Bearer,
}

#[derive(Clone)]
struct Fixture {
    address: String,
    access: Access,
}

#[cfg(test)]
fn unauthorized(address: &str) -> Response {
    let realm = format!("Bearer realm=\"http://{address}/token\",service=\"fixture\"");
    let mut headers = HeaderMap::new();
    headers.insert("www-authenticate", HeaderValue::from_str(&realm).unwrap());
    (StatusCode::UNAUTHORIZED, headers).into_response()
}

#[cfg(test)]
fn bearer(headers: &HeaderMap) -> bool {
    let wanted = format!("Bearer {TOKEN}");
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        == Some(wanted.as_str())
}

#[cfg(test)]
async fn token(RawQuery(query): RawQuery) -> Response {
    let query = query.unwrap_or_default();
    let named = query.contains("scope=repository") && query.contains("pull");
    if !named || !query.contains("service=fixture") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    Json(json!({ "token": TOKEN })).into_response()
}

#[cfg(test)]
fn challenged(fixture: &Fixture, headers: &HeaderMap) -> bool {
    fixture.access == Access::Bearer && !bearer(headers)
}

#[cfg(test)]
async fn listing(State(fixture): State<Fixture>, request: Request) -> Response {
    if challenged(&fixture, request.headers()) {
        return unauthorized(&fixture.address);
    }
    let path = request.uri().path();
    if path.starts_with("/v2/private/") {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !path.starts_with("/v2/team/app/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if request.uri().query().unwrap_or_default().contains("last=") {
        return Json(json!({ "name": "team/app", "tags": ["1.3.0", "latest"] })).into_response();
    }
    let mut headers = HeaderMap::new();
    let next = "</v2/team/app/tags/list?last=1.2.0&n=1000>; rel=\"next\"";
    headers.insert("link", HeaderValue::from_static(next));
    let first = json!({ "name": "team/app", "tags": ["1.1.0", "1.2.0"] });
    (headers, Json(first)).into_response()
}

#[cfg(test)]
async fn manifest(State(fixture): State<Fixture>, request: Request) -> Response {
    if challenged(&fixture, request.headers()) {
        return unauthorized(&fixture.address);
    }
    let accept = request.headers().get("accept");
    let accept = accept.and_then(|value| value.to_str().ok());
    let accepts_index = accept.is_some_and(|types| types.contains("image.index"));
    if !request.uri().path().starts_with("/v2/team/app/") || !accepts_index {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut answer = HeaderMap::new();
    answer.insert("docker-content-digest", HeaderValue::from_static(DIGEST));
    (StatusCode::OK, answer).into_response()
}

#[cfg(test)]
async fn serve(access: Access) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let fixture = Fixture {
        address: address.clone(),
        access,
    };
    let router = Router::new()
        .route("/token", get(token))
        .route("/v2/{*rest}", get(listing).head(manifest))
        .with_state(fixture);
    drop(tokio::spawn(
        async move { axum::serve(listener, router).await },
    ));
    address
}

#[cfg(test)]
async fn closed_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().to_string()
}

#[cfg(test)]
fn image(address: &str, rest: &str) -> Image {
    Image::parse(&ImageRef::new(format!("{address}/{rest}")).unwrap()).unwrap()
}

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[test]
fn every_page_of_tags_is_read_after_an_anonymous_token() {
    block_on(async {
        let address = serve(Access::Bearer).await;
        let found = image(&address, "team/app:1.0.0");
        let tags = OciRegistry::new()
            .unwrap()
            .tags(found.address())
            .await
            .unwrap();
        let names: Vec<&str> = tags.iter().map(TagName::as_str).collect();
        assert_eq!(names, ["1.1.0", "1.2.0", "1.3.0", "latest"]);
    });
}

#[test]
fn a_newer_tag_is_detected_from_the_registry_tags() {
    block_on(async {
        let address = serve(Access::Open).await;
        let found = image(&address, "team/app:1.1.0");
        let tags = OciRegistry::new()
            .unwrap()
            .tags(found.address())
            .await
            .unwrap();
        let rule = UpdateRule::new(Selection::Level(UpdateLevel::Minor));
        assert_eq!(rule.newest(found.tag(), &tags).unwrap().as_str(), "1.3.0");
    });
}

#[test]
fn the_digest_of_a_tag_is_the_one_of_its_index_manifest() {
    block_on(async {
        let address = serve(Access::Bearer).await;
        let found = image(&address, "team/app:latest");
        let registry = OciRegistry::new().unwrap();
        let digest = registry.digest(found.address(), found.tag()).await.unwrap();
        assert_eq!(digest.as_str(), DIGEST);
    });
}

#[test]
fn a_private_image_is_denied_and_an_unknown_one_is_missing() {
    block_on(async {
        let address = serve(Access::Bearer).await;
        let registry = OciRegistry::new().unwrap();
        let private = image(&address, "private/app:1");
        let denied = registry.tags(private.address()).await;
        assert_eq!(denied, Err(RegistryError::Denied));
        let unknown = image(&address, "other/app:1");
        let missing = registry.tags(unknown.address()).await;
        assert_eq!(missing, Err(RegistryError::Missing));
    });
}

#[test]
fn a_registry_that_is_down_is_unreachable() {
    block_on(async {
        let address = closed_address().await;
        let found = image(&address, "team/app:1");
        let result = OciRegistry::new().unwrap().tags(found.address()).await;
        assert_eq!(result, Err(RegistryError::Unreachable));
    });
}
