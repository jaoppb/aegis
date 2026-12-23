//! The dashboard shell: the static files of the web app, which which the controller embeds in its
//! binary and serves at `/` beside the `/v1` API.
//!
//! The shell holds no data: everything the app shows comes from `/v1`, which keeps its guard. So
//! the shell is served to any tailnet peer that reaches the controller, before the role and `Host`
//! checks, and the app can show the operator why `/v1` refused it (`403`, `421`). Its routes are
//! explicit, with no catch-all, so every `/v1` path keeps its answer.

mod content_type;
mod files;

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY};
use axum::http::{HeaderValue, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use super::extract::Named;
use super::refusal::{method_not_allowed, no_such_route};
use files::{ASSETS, Asset, INDEX};
pub use files::{EmbeddedFile, Shell};

/// The first path segment of each client route of the app. Each serves `index.html`, and so does
/// any path below it, so a reload of a deep link reaches the app.
pub(super) const CLIENT_ROUTES: [&str; 3] = ["hosts", "events", "sync"];

/// The first path segments that are not top-level files: the API, the assets and the client
/// routes.
pub(super) fn reserved() -> impl Iterator<Item = &'static str> {
    ["v1", ASSETS].into_iter().chain(CLIENT_ROUTES)
}

/// What a page of the shell may load: its own scripts, styles and images, and nothing else.
const POLICY: &str = "default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// The caching of a file whose name changes with its content.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// The caching of a file whose name stays the same across builds.
const REVALIDATED: &str = "no-cache";

type Shared = Arc<Shell>;

/// The answer with the file at `key`, or a problem `404` when the shell has none.
fn served(shell: &Shell, key: &str) -> Response {
    shell.asset(key).map_or_else(
        || no_such_route().into_response(),
        |asset| answer(key, asset),
    )
}

fn answer(key: &str, asset: &Asset) -> Response {
    let hashed = key
        .strip_prefix(ASSETS)
        .is_some_and(|rest| rest.starts_with('/'));
    let cache = if hashed { IMMUTABLE } else { REVALIDATED };
    let headers = [
        (CONTENT_TYPE, HeaderValue::from_static(asset.media())),
        (CACHE_CONTROL, HeaderValue::from_static(cache)),
        (CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY)),
        (REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
    ];
    (headers, asset.bytes()).into_response()
}

/// `index.html`, for `/` and every client route.
async fn index(State(shell): State<Shared>) -> Response {
    served(&shell, INDEX)
}

/// A top-level file, at the route registered for its name.
async fn top_level(State(shell): State<Shared>, uri: Uri) -> Response {
    served(&shell, uri.path().trim_start_matches('/'))
}

/// A file under `assets/`.
async fn asset(State(shell): State<Shared>, file: Named<String>) -> Response {
    served(&shell, &format!("{ASSETS}/{}", file.into_inner()))
}

/// The routes of the client route whose first segment is `segment`: the segment and every path
/// below it serve `index.html`.
fn with_page(routes: Router<Shared>, segment: &&str) -> Router<Shared> {
    routes
        .route(&format!("/{segment}"), get(index))
        .route(&format!("/{segment}/{{*rest}}"), get(index))
}

/// The routes of `shell`: `/` and the client routes serve `index.html`, each top-level file has
/// its own route and `/assets/{*file}` serves the assets. They take `GET` and `HEAD`, and any other
/// method is a problem `405`. There is no fallback, so the router merges beside the API's without a
/// conflict.
pub(super) fn router_of(shell: Shell) -> Router {
    let names = shell.top_level();
    let root = Router::new().route("/", get(index));
    let pages = CLIENT_ROUTES.iter().fold(root, with_page);
    let files = names.iter().fold(pages, |all, name| {
        all.route(&format!("/{name}"), get(top_level))
    });
    files
        .route(&format!("/{ASSETS}/{{*file}}"), get(asset))
        .method_not_allowed_fallback(|| async { method_not_allowed() })
        .with_state(Arc::new(shell))
}
