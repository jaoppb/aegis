//! The controller's side of a restore: `GET` the archives of a volume, `GET` one archive and `POST`
//! a restoration. Each call is for an operator, and the controller carries it to the agent of the
//! host and streams the answer or the archive back, without keeping any of it.

use std::sync::Arc;

use aegis_api::version_1::{
    ARCHIVE_PATH, ARCHIVES_PATH, ArchiveListing, RESTORATIONS_PATH, Restoration,
};
use aegis_domain::HostName;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};

use super::{Shared, describe};
use crate::api::refusal::Refusal;
use crate::api::volume_address::{ArchiveAddress, VolumeAddress, wait_seconds};
use crate::api::{ApiClient, ClientError, Upload};

/// The routes of the restore resources, to be served behind the operator check.
pub(super) fn routes(shared: Arc<Shared>) -> Router {
    Router::new()
        .route(ARCHIVES_PATH, get(list))
        .route(ARCHIVE_PATH, get(read))
        .route(RESTORATIONS_PATH, post(restore))
        .with_state(shared)
}

/// The client of the agent of `host`, when the controller has one.
fn agent_of<'shared>(
    shared: &'shared Shared,
    host: &HostName,
) -> Result<&'shared ApiClient, Refusal> {
    shared.agents.get(host).ok_or_else(|| {
        Refusal::new(
            StatusCode::NOT_FOUND,
            &"the controller has no agent for the host",
        )
    })
}

/// What the agent refused, passed on when it is something the operator can act on; anything else
/// is a failure of the agent, not of the request.
fn relayed(error: ClientError) -> Refusal {
    let actionable = [
        StatusCode::BAD_REQUEST,
        StatusCode::NOT_FOUND,
        StatusCode::CONFLICT,
    ];
    match error {
        ClientError::Refused(status, reason) if actionable.contains(&status) => {
            Refusal::new(status, &reason)
        }
        other => Refusal::new(StatusCode::BAD_GATEWAY, &describe(&other)),
    }
}

async fn list(
    State(shared): State<Arc<Shared>>,
    Path(address): Path<VolumeAddress>,
) -> Result<Json<ArchiveListing>, Refusal> {
    let agent = agent_of(&shared, &address.host()?)?;
    let listing = agent.archives(&address.route()?).await;
    listing.map(Json).map_err(relayed)
}

/// A chunk of an agent's answer, or the error that cut it short, and the answer to read on from.
struct Pull {
    chunk: Result<Vec<u8>, reqwest::Error>,
    response: reqwest::Response,
}

async fn pull(mut response: reqwest::Response) -> Option<Pull> {
    let read = response.chunk().await;
    let chunk = match read {
        Ok(Some(bytes)) => Ok(bytes.to_vec()),
        Ok(None) => return None,
        Err(error) => Err(error),
    };
    Some(Pull { chunk, response })
}

async fn read(
    State(shared): State<Arc<Shared>>,
    Path(address): Path<ArchiveAddress>,
) -> Result<Body, Refusal> {
    let route = address.volume().route()?;
    let agent = agent_of(&shared, &address.volume().host()?)?;
    let response = agent.archive(&route, address.name()).await;
    let step =
        |response| async move { pull(response).await.map(|each| (each.chunk, each.response)) };
    let stream = futures_util::stream::unfold(response.map_err(relayed)?, step);
    Ok(Body::from_stream(stream))
}

async fn restore(
    State(shared): State<Arc<Shared>>,
    Path(address): Path<VolumeAddress>,
    request: Request,
) -> Result<Json<Restoration>, Refusal> {
    let route = address.route()?;
    let agent = agent_of(&shared, &address.host()?)?;
    let wait = wait_seconds(request.headers())?;
    let body = reqwest::Body::wrap_stream(request.into_body().into_data_stream());
    let done = agent.restore(&route, Upload::new(body, wait)).await;
    done.map(Json).map_err(relayed)
}
