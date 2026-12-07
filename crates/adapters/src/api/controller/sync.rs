//! `POST /v1/syncs` and `POST /v1/hosts/{host}/syncs`: an operator asks the controller to look at
//! the repository now and make the agents converge, instead of waiting for the next poll.

use std::sync::Arc;

use aegis_api::version_1::{
    HOST_SYNCS_PATH, HostSync, SYNCS_PATH, StatusReport, SyncRequest, SyncResponse,
};
use aegis_application::{Assignment, Observe, Setback, SkipKind, Synced, Unsyncable};
use aegis_domain::{HostName, HostNames, StackName};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use tracing::Instrument;

use super::Shared;
use super::orchestration::{Orchestrator, Traced};
use crate::api::refusal::Refusal;

/// What a sync handler works with: the controller's state and the poller that fetches.
struct Syncing<Obs> {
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
    named
        .transpose()
        .map_err(|error| Refusal::new(StatusCode::BAD_REQUEST, &error))
}

/// Why there is no commit to sync to: a remote that cannot be fetched is a bad gateway, anything
/// else a conflict with the state of the repository.
fn refusal_of(error: &Unsyncable) -> Refusal {
    let status = match error {
        Unsyncable::Unreachable(_) => StatusCode::BAD_GATEWAY,
        Unsyncable::Unloadable(_) | Unsyncable::Unloaded => StatusCode::CONFLICT,
    };
    Refusal::new(status, error)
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

async fn sync_all<Obs>(
    State(syncing): State<Syncing<Obs>>,
    Json(request): Json<SyncRequest>,
) -> Result<Json<SyncResponse>, Refusal>
where
    Obs: Observe + Send + Sync + 'static,
{
    let hosts = syncing.shared.mapped();
    run(&syncing, hosts, &request).await
}

async fn sync_host<Obs>(
    State(syncing): State<Syncing<Obs>>,
    Path(name): Path<String>,
    Json(request): Json<SyncRequest>,
) -> Result<Json<SyncResponse>, Refusal>
where
    Obs: Observe + Send + Sync + 'static,
{
    let host =
        HostName::new(name).map_err(|error| Refusal::new(StatusCode::BAD_REQUEST, &error))?;
    let mapped = syncing.shared.agents.contains_key(&host);
    let found = mapped.then_some(()).ok_or_else(|| {
        Refusal::new(
            StatusCode::NOT_FOUND,
            &"the controller has no agent for the host",
        )
    });
    found?;
    run(&syncing, HostNames::from_iter([host]), &request).await
}
