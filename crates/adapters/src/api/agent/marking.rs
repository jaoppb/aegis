//! The agent's markers as a resource: `GET /v1/markers` lists the commits it rolled back and
//! `DELETE /v1/markers/{project}` forgets one, so it tries its commit again at the next
//! reconcile. Both are for the controller, which relays them to an operator.
//!
//! Neither takes the reconcile turn: a marker is one file, and the worst a race costs is one more
//! try of a commit.

use aegis_api::version_1::{MARKER_PATH, MARKERS_PATH, MarkerListing, MarkerStatus, ProblemKind};
use aegis_domain::ProjectName;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};

use crate::Markers;
use crate::api::extract::Named;
use crate::api::refusal::{Refusal, malformed};

/// The routes of the markers kept in `markers`.
pub(super) fn routes(markers: Markers) -> Router {
    Router::new()
        .route(MARKERS_PATH, get(list))
        .route(MARKER_PATH, delete(clear))
        .with_state(markers)
}

async fn list(State(markers): State<Markers>) -> Json<MarkerListing> {
    let found = markers.list().await;
    Json(MarkerListing::new(
        found.iter().map(MarkerStatus::from).collect(),
    ))
}

fn no_such_marker() -> Refusal {
    let detail = "the project has no marker";
    Refusal::new(StatusCode::NOT_FOUND, ProblemKind::NoSuchMarker, &detail)
}

async fn clear(State(markers): State<Markers>, name: Named<String>) -> Result<StatusCode, Refusal> {
    let text = name.into_inner();
    let project =
        ProjectName::parse(&text).ok_or_else(|| malformed(&"not an Aegis project name"))?;
    markers.read(&project).await.ok_or_else(no_such_marker)?;
    markers.clear(&project).await;
    Ok(StatusCode::NO_CONTENT)
}
