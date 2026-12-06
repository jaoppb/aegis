//! What the controller remembers of its last look at the registries, and `GET /v1/updates`.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aegis_api::version_1::{
    ServiceUpdate, UPDATES_PATH, UpdateKind, UpdateOutcome, UpdateSite, UpdatesStatus,
};
use aegis_application::{Finding, Findings, Registry, UpdateScan, Verdict};
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};

use super::Shared;

/// The findings of one look and when it was.
#[derive(Debug)]
pub(super) struct Looked {
    when: Instant,
    findings: Findings,
}

impl Looked {
    pub(super) fn now(findings: Findings) -> Self {
        Self {
            when: Instant::now(),
            findings,
        }
    }

    /// The wire form: how long ago the look was and what it found.
    pub(super) fn status(&self) -> UpdatesStatus {
        let ago = Instant::now()
            .saturating_duration_since(self.when)
            .as_secs();
        let services = self.findings.iter().map(service_update).collect();
        UpdatesStatus::new(ago, services)
    }
}

fn service_update(finding: &Finding) -> ServiceUpdate {
    let site = finding.site();
    let named = UpdateSite::new(
        site.host().as_str(),
        site.stack().as_str(),
        site.service().as_str(),
    );
    let image = finding.image().map(ToString::to_string);
    ServiceUpdate::new(named, image, outcome(finding.verdict()))
}

fn outcome(verdict: &Verdict) -> UpdateOutcome {
    match verdict {
        Verdict::Manual => UpdateOutcome::new(UpdateKind::Manual),
        Verdict::Built => UpdateOutcome::new(UpdateKind::Built),
        Verdict::UpToDate => UpdateOutcome::new(UpdateKind::UpToDate),
        Verdict::Skipped(reason) => {
            UpdateOutcome::new(UpdateKind::Skipped).with_detail(reason.to_string())
        }
        Verdict::NewerTag(tag) => {
            UpdateOutcome::new(UpdateKind::NewerTag).with_detail(tag.as_str())
        }
        Verdict::DigestChanged(digest) => {
            UpdateOutcome::new(UpdateKind::DigestChanged).with_detail(digest.as_str())
        }
        Verdict::Unpinned(digest) => {
            UpdateOutcome::new(UpdateKind::Unpinned).with_detail(digest.as_str())
        }
        Verdict::Failed(error) => {
            UpdateOutcome::new(UpdateKind::Failed).with_detail(error.to_string())
        }
    }
}

async fn latest(State(shared): State<Arc<Shared>>) -> Json<UpdatesStatus> {
    let status = shared
        .looked()
        .as_ref()
        .map_or_else(UpdatesStatus::not_yet, Looked::status);
    Json(status)
}

/// `GET /v1/updates` alone.
pub(super) fn routes(shared: Arc<Shared>) -> Router {
    Router::new()
        .route(UPDATES_PATH, get(latest))
        .with_state(shared)
}

/// Look at the registries for the services of the newest good commit and keep what was found.
pub(super) async fn check<Reg: Registry + Sync>(shared: &Shared, scan: &UpdateScan<Reg>) {
    let state = shared
        .book()
        .fleet
        .goal()
        .map(|goal| goal.outcome().state().clone());
    let Some(desired) = state else { return };
    let findings = scan.scan(&desired).await;
    *shared.looked() = Some(Looked::now(findings));
}

/// [`check`] every `interval`, forever.
pub(super) async fn watch<Reg: Registry + Sync>(
    shared: &Shared,
    scan: &UpdateScan<Reg>,
    interval: Duration,
) -> Infallible {
    loop {
        check(shared, scan).await;
        tokio::time::sleep(interval).await;
    }
}
