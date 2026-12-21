//! The controller's side of a restore: `GET` the archives of a volume, `GET` one archive and `POST`
//! a restoration. Each call is for an operator, and the controller carries it to the agent of the
//! host and streams the answer or the archive back, without keeping any of it.

use crate::api::documented::{BadGateway, Conflict, Malformed, NotFound, OperatorCalls};
use std::sync::Arc;

use aegis_api::version_1::{
    ARCHIVE_PATH, ARCHIVES_PATH, ArchiveListing, ProblemKind, RESTORATIONS_PATH, Restoration,
};
use aegis_domain::HostName;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};

use super::Shared;
use crate::api::extract::Named;
use crate::api::refusal::{Refusal, no_such_host};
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
pub(super) fn agent_of<'shared>(
    shared: &'shared Shared,
    host: &HostName,
) -> Result<&'shared ApiClient, Refusal> {
    shared.agents.get(host).ok_or_else(no_such_host)
}

/// The statuses of an agent's refusal that an operator can act on.
const ACTIONABLE: [u16; 3] = [400, 404, 409];

/// How a call to the agent failed, in fixed words.
fn words(error: &ClientError) -> &'static str {
    match error {
        ClientError::Refused(_) => "the agent refused the call",
        ClientError::Transport(cause) if cause.is_timeout() => "the agent timed out",
        ClientError::Transport(cause) if cause.is_connect() => "the agent is unreachable",
        ClientError::TooLarge => "the agent reply is too large",
        ClientError::Undecodable => "the agent reply cannot be read",
        ClientError::Transport(_) => "the call to the agent failed",
    }
}

/// What the agent refused, passed on with its kind and detail when it is something the operator
/// can act on; anything else is a failure of the agent, not of the request.
pub(super) fn relayed(error: ClientError) -> Refusal {
    match error {
        ClientError::Refused(problem) if ACTIONABLE.contains(&problem.status()) => {
            Refusal::relayed(problem)
        }
        other => Refusal::new(
            StatusCode::BAD_GATEWAY,
            ProblemKind::AgentFailed,
            &words(&other),
        ),
    }
}

#[utoipa::path(
    get,
    path = ARCHIVES_PATH,
    operation_id = "list_archives",
    tag = "operator",
    params(
        ("host" = String, Path, description = "The host of the stack."),
        ("stack" = String, Path, description = "The stack."),
        ("volume" = String, Path, description = "The volume, by its name in `compose.yaml`."),
    ),
    responses(
        (status = 200, description = "The archives of the volume, newest first.", body = ArchiveListing),
        OperatorCalls, Malformed, NotFound, Conflict, BadGateway,
    ),
)]
pub(super) async fn list(
    State(shared): State<Arc<Shared>>,
    address: Named<VolumeAddress>,
) -> Result<Json<ArchiveListing>, Refusal> {
    let address = address.into_inner();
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

#[utoipa::path(
    get,
    path = ARCHIVE_PATH,
    operation_id = "download_archive",
    tag = "operator",
    params(
        ("host" = String, Path, description = "The host of the stack."),
        ("stack" = String, Path, description = "The stack."),
        ("volume" = String, Path, description = "The volume, by its name in `compose.yaml`."),
        ("archive" = String, Path, description = "The file name of the archive."),
    ),
    responses(
        (status = 200, description = "The encrypted archive, streamed.", body = Vec<u8>, content_type = "application/octet-stream"),
        OperatorCalls, Malformed, NotFound, Conflict, BadGateway,
    ),
)]
pub(super) async fn read(
    State(shared): State<Arc<Shared>>,
    address: Named<ArchiveAddress>,
) -> Result<Body, Refusal> {
    let address = address.into_inner();
    let route = address.volume().route()?;
    let agent = agent_of(&shared, &address.volume().host()?)?;
    let response = agent.archive(&route, address.name()).await;
    let step =
        |response| async move { pull(response).await.map(|each| (each.chunk, each.response)) };
    let stream = futures_util::stream::unfold(response.map_err(relayed)?, step);
    Ok(Body::from_stream(stream))
}

#[utoipa::path(
    post,
    path = RESTORATIONS_PATH,
    operation_id = "restore_volume",
    tag = "operator",
    params(
        ("host" = String, Path, description = "The host of the stack."),
        ("stack" = String, Path, description = "The stack."),
        ("volume" = String, Path, description = "The volume, by its name in `compose.yaml`."),
        ("x-aegis-wait-seconds" = Option<u64>, Header, description = "Seconds the restored stack may take to be healthy."),
    ),
    request_body(content = Vec<u8>, content_type = "application/x-tar"),
    responses(
        (status = 200, description = "The restore ended; the outcome says how.", body = Restoration),
        OperatorCalls, Malformed, NotFound, Conflict, BadGateway,
    ),
)]
pub(super) async fn restore(
    State(shared): State<Arc<Shared>>,
    address: Named<VolumeAddress>,
    request: Request,
) -> Result<Json<Restoration>, Refusal> {
    let address = address.into_inner();
    let route = address.route()?;
    let agent = agent_of(&shared, &address.host()?)?;
    let wait = wait_seconds(request.headers())?;
    let body = reqwest::Body::wrap_stream(request.into_body().into_data_stream());
    let done = agent.restore(&route, Upload::new(body, wait)).await;
    done.map(Json).map_err(relayed)
}
