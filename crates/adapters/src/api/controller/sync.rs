//! `POST /v1/syncs` and `POST /v1/hosts/{host}/syncs`: an operator asks the controller to look at
//! the repository now and make the agents converge, instead of waiting for the next poll.

use crate::api::documented::{BadGateway, Conflict, Malformed, NotFound, OperatorCalls};
use std::sync::Arc;

use aegis_api::version_1::{
    HOST_SYNCS_PATH, HostSync, ProblemKind, SYNCS_PATH, StatusReport, SyncRequest, SyncResponse,
};
use aegis_application::{Assignment, Observe, Setback, SkipKind, Synced, Unsyncable};
use aegis_domain::{HostName, HostNames, StackName};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use tracing::Instrument;

use super::Shared;
use super::orchestration::{Orchestrator, Traced};
use crate::api::extract::{Named, Sent};
use crate::api::refusal::{Refusal, malformed, no_such_host};

/// What a sync handler works with: the controller's state and the poller that fetches.
pub(super) struct Syncing<Obs> {
    syncer: Arc<Orchestrator>,
    shared: Arc<Shared>,
    poller: Arc<Obs>,
}

impl<Obs> Clone for Syncing<Obs> {
    fn clone(&self) -> Self {
        Self {
            syncer: Arc::clone(&self.syncer),
            shared: Arc::clone(&self.shared),
            poller: Arc::clone(&self.poller),
        }
    }
}

/// The routes of the sync resource, to be served behind the operator check.
pub(super) fn routes<Obs>(
    syncer: Arc<Orchestrator>,
    shared: Arc<Shared>,
    poller: Arc<Obs>,
) -> Router
where
    Obs: Observe + Send + Sync + 'static,
{
    Router::new()
        .route(SYNCS_PATH, post(sync_all::<Obs>))
        .route(HOST_SYNCS_PATH, post(sync_host::<Obs>))
        .with_state(Syncing {
            syncer,
            shared,
            poller,
        })
}

/// The stack a request limits the sync to, when it names one.
fn stack_of(request: &SyncRequest) -> Result<Option<StackName>, Refusal> {
    let named = request.stack().map(StackName::new);
    named.transpose().map_err(|error| malformed(&error))
}

/// Why there is no commit to sync to: a remote that cannot be fetched is a bad gateway, anything
/// else a conflict with the state of the repository. What git said of the fetch can name the
/// remote, so it stays out of the body.
fn refusal_of(error: &Unsyncable) -> Refusal {
    match error {
        Unsyncable::Unreachable(_) => Refusal::new(
            StatusCode::BAD_GATEWAY,
            ProblemKind::RepositoryUnreachable,
            &"the repository cannot be fetched",
        ),
        Unsyncable::Unloadable(_) => Refusal::new(
            StatusCode::CONFLICT,
            ProblemKind::CommitUnreadable,
            &"the newest commit cannot be read",
        ),
        Unsyncable::Unloaded => Refusal::new(
            StatusCode::CONFLICT,
            ProblemKind::NotReady,
            &"no commit has loaded yet",
        ),
    }
}

/// What an operator reads of a host whose sync has no report.
fn words(setback: &Setback) -> String {
    match setback {
        Setback::Skipped(SkipKind::NoAgent) => "the host has no agent".to_owned(),
        Setback::Skipped(SkipKind::Running) => {
            "a reconcile is already running on this host".to_owned()
        }
        Setback::Failed(failure) => failure.to_string(),
        Setback::Lost => "the sync task failed".to_owned(),
    }
}

fn summary(synced: &Synced<StatusReport>) -> HostSync {
    let host = synced.host().as_str();
    match synced.result() {
        Ok(report) => HostSync::done(host, report.clone()),
        Err(setback) => HostSync::failed(host, words(setback)),
    }
}

async fn run<Obs>(
    syncing: &Syncing<Obs>,
    hosts: HostNames,
    request: &SyncRequest,
) -> Result<Json<SyncResponse>, Refusal>
where
    Obs: Observe + Send + Sync + 'static,
{
    let assignment = Assignment::new(hosts).only(stack_of(request)?);
    let synced = syncing
        .syncer
        .sync(&Traced::new(&syncing.poller), &assignment)
        .instrument(tracing::info_span!("sync"))
        .await
        .map_err(|error| refusal_of(&error))?;
    Ok(Json(SyncResponse::new(
        synced.iter().map(summary).collect(),
    )))
}

#[utoipa::path(
    post,
    path = SYNCS_PATH,
    operation_id = "sync_fleet",
    tag = "operator",
    request_body = SyncRequest,
    responses(
        (status = 200, description = "The syncs ran; each host's result is in the body.", body = SyncResponse),
        OperatorCalls, Malformed, Conflict, BadGateway,
    ),
)]
pub(super) async fn sync_all<Obs>(
    State(syncing): State<Syncing<Obs>>,
    sent: Sent<SyncRequest>,
) -> Result<Json<SyncResponse>, Refusal>
where
    Obs: Observe + Send + Sync + 'static,
{
    let hosts = syncing.shared.mapped();
    run(&syncing, hosts, &sent.into_inner()).await
}

#[utoipa::path(
    post,
    path = HOST_SYNCS_PATH,
    operation_id = "sync_host",
    tag = "operator",
    params(("host" = String, Path, description = "The host to sync.")),
    request_body = SyncRequest,
    responses(
        (status = 200, description = "The sync ran; the host's result is in the body.", body = SyncResponse),
        OperatorCalls, Malformed, NotFound, Conflict, BadGateway,
    ),
)]
pub(super) async fn sync_host<Obs>(
    State(syncing): State<Syncing<Obs>>,
    name: Named<String>,
    sent: Sent<SyncRequest>,
) -> Result<Json<SyncResponse>, Refusal>
where
    Obs: Observe + Send + Sync + 'static,
{
    let host = HostName::new(name.into_inner()).map_err(|error| malformed(&error))?;
    let mapped = syncing.shared.agents.contains_key(&host);
    mapped.then_some(()).ok_or_else(no_such_host)?;
    run(&syncing, HostNames::from_iter([host]), &sent.into_inner()).await
}
