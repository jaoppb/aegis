//! The controller's side of the markers: `GET /v1/hosts/{host}/markers` and
//! `DELETE /v1/hosts/{host}/markers/{project}`. Each call is for an operator, and the controller
//! carries it to the agent of the host and relays the answer, keeping nothing.

use std::sync::Arc;

use aegis_api::version_1::{HOST_MARKER_PATH, HOST_MARKERS_PATH, MarkerListing};
use aegis_domain::{HostName, ProjectName};
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get};

use super::Shared;
use super::restore::{agent_of, relayed};
use crate::api::documented::{BadGateway, Malformed, NotFound, OperatorCalls};
use crate::api::extract::Named;
use crate::api::refusal::{Refusal, malformed};

/// The routes of the marker resources, to be served behind the operator check.
pub(super) fn routes(shared: Arc<Shared>) -> Router {
    Router::new()
        .route(HOST_MARKERS_PATH, get(list))
        .route(HOST_MARKER_PATH, delete(clear))
        .with_state(shared)
}

fn host_of(name: String) -> Result<HostName, Refusal> {
    HostName::new(name).map_err(|error| malformed(&error))
}

#[utoipa::path(
    get,
    path = HOST_MARKERS_PATH,
    operation_id = "list_markers",
    tag = "operator",
    params(("host" = String, Path, description = "The host whose agent holds the markers.")),
    responses(
        (status = 200, description = "The commits the agent rolled back and will not try again.", body = MarkerListing),
        OperatorCalls, Malformed, NotFound, BadGateway,
    ),
)]
pub(super) async fn list(
    State(shared): State<Arc<Shared>>,
    host: Named<String>,
) -> Result<Json<MarkerListing>, Refusal> {
    let host = host_of(host.into_inner())?;
    let listing = agent_of(&shared, &host)?.markers().await;
    listing.map(Json).map_err(relayed)
}

/// The project a path names, an Aegis project name.
fn project_of(name: &str) -> Result<ProjectName, Refusal> {
    ProjectName::parse(name).ok_or_else(|| malformed(&"not an Aegis project name"))
}

#[utoipa::path(
    delete,
    path = HOST_MARKER_PATH,
    operation_id = "clear_marker",
    tag = "operator",
    params(
        ("host" = String, Path, description = "The host whose agent holds the marker."),
        ("project" = String, Path, description = "The project, such as `aegis-web`."),
    ),
    responses(
        (status = 204, description = "The marker is cleared; the agent tries its commit again at the next reconcile."),
        OperatorCalls, Malformed, NotFound, BadGateway,
    ),
)]
pub(super) async fn clear(
    State(shared): State<Arc<Shared>>,
    address: Named<MarkerAddress>,
) -> Result<StatusCode, Refusal> {
    let address = address.into_inner();
    let host = host_of(address.host)?;
    let project = project_of(&address.project)?;
    let agent = agent_of(&shared, &host)?;
    agent.clear_marker(&project).await.map_err(relayed)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The host and the project of a marker's path.
#[derive(serde::Deserialize)]
pub(super) struct MarkerAddress {
    host: String,
    project: String,
}
