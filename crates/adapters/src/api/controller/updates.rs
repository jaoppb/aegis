//! What the controller remembers of its last look at the registries, and `GET /v1/updates`.

use crate::api::documented::OperatorCalls;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aegis_api::version_1::{
    BumpKind, PinHome, PinSidecar, PinSite, PinUpdate, ServiceUpdate, StackBumped, UPDATES_PATH,
    UpdateKind, UpdateOutcome, UpdateSite, UpdatesStatus,
};
use aegis_application::{
    BumpOutcome, Bumper, Bumps, Event, Events, Finding, Findings, Forge, Goal, PinFinding,
    PinFindings, PinHome as FoundHome, Publisher, Registry, StackBump, UpdateEvent, UpdateScan,
    Verdict,
};
use aegis_domain::Sidecar;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};

use super::Shared;
use crate::logging::Tracing;

/// The findings of one look and when it was.
#[derive(Debug)]
pub(super) struct Looked {
    when: Instant,
    findings: Findings,
    bumps: Bumps,
    pins: PinFindings,
}

impl Looked {
    pub(super) fn now(findings: Findings, pins: PinFindings) -> Self {
        Self {
            when: Instant::now(),
            findings,
            bumps: Bumps::default(),
            pins,
        }
    }

    fn with_bumps(self, bumps: Bumps) -> Self {
        Self { bumps, ..self }
    }

    /// The wire form: how long ago the look was and what it found.
    pub(super) fn status(&self) -> UpdatesStatus {
        let ago = Instant::now()
            .saturating_duration_since(self.when)
            .as_secs();
        let services = self.findings.iter().map(service_update).collect();
        let bumps = self.bumps.iter().map(stack_bumped).collect();
        let pins = self.pins.iter().map(pin_update).collect();
        UpdatesStatus::new(ago, services)
            .with_bumps(bumps)
            .with_pins(pins)
    }
}

fn pin_update(finding: &PinFinding) -> PinUpdate {
    let home = match finding.home() {
        FoundHome::Fleet => PinHome::Fleet,
        FoundHome::Stack(site) => PinHome::Stack {
            host: site.host().to_string(),
            stack: site.stack().to_string(),
        },
    };
    let sidecar = match finding.sidecar() {
        Sidecar::Tailscale => PinSidecar::Tailscale,
        Sidecar::Caddy => PinSidecar::Caddy,
    };
    let site = PinSite::new(home, sidecar);
    let image = finding.image().to_string();
    PinUpdate::new(site, image, outcome(finding.verdict())).with_policy(finding.policy().policy())
}

fn stack_bumped(bump: &StackBump) -> StackBumped {
    let (host, stack) = (bump.host().to_string(), bump.stack().to_string());
    let (kind, detail) = match bump.outcome() {
        BumpOutcome::Proposed(url) => (BumpKind::Proposed, url.to_string()),
        BumpOutcome::Waiting(url) => (BumpKind::Merging, url.to_string()),
        BumpOutcome::Merged(url) => (BumpKind::Merged, url.to_string()),
        BumpOutcome::Failed(reason) => (BumpKind::CommitFailed, reason.to_string()),
    };
    StackBumped::new(host, stack, kind).with_detail(detail)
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
        Verdict::BuiltIn => UpdateOutcome::new(UpdateKind::BuiltIn),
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

#[utoipa::path(
    get,
    path = UPDATES_PATH,
    operation_id = "list_updates",
    tag = "operator",
    responses(
        (status = 200, description = "The newer images the last look found.", body = UpdatesStatus),
        OperatorCalls,
    ),
)]
pub(super) async fn latest(State(shared): State<Arc<Shared>>) -> Json<UpdatesStatus> {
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

/// The newest good commit and what the registries hold for its services.
struct Seen {
    goal: Goal,
    findings: Findings,
    pins: PinFindings,
}

/// Look at the registries for the services of the newest good commit and keep what was found.
async fn look<Reg: Registry + Sync>(shared: &Shared, scan: &UpdateScan<Reg>) -> Option<Seen> {
    let goal = shared.book().fleet.goal().cloned()?;
    let findings = scan.scan(goal.outcome().state()).await;
    let pins = scan.scan_pins(goal.outcome().state()).await;
    *shared.looked() = Some(Looked::now(findings.clone(), pins.clone()));
    Some(Seen {
        goal,
        findings,
        pins,
    })
}

/// Return once a commit has loaded, saying so when there is none yet.
async fn first_commit(shared: &Shared) {
    // Subscribed before the first read, so a commit that loads in between is not missed.
    let mut changes = shared.changes.subscribe();
    if !shared.awaits_commit() {
        return;
    }
    Tracing.record(&Event::Updates(UpdateEvent::AwaitingCommit));
    while shared.awaits_commit() && changes.changed().await.is_some() {}
}

/// [`look`] and keep what was found.
pub(super) async fn check<Reg: Registry + Sync>(shared: &Shared, scan: &UpdateScan<Reg>) {
    drop(look(shared, scan).await);
}

/// What looking at the registries and putting newer images into git takes.
#[derive(Debug)]
pub struct Upkeep<Reg, Publish, Frg> {
    scan: UpdateScan<Reg>,
    bumper: Bumper<Reg, Publish, Frg>,
}

impl<Reg, Publish, Frg> Upkeep<Reg, Publish, Frg> {
    /// An upkeep that looks with `scan` and puts what it finds into git with `bumper`.
    #[must_use]
    pub const fn new(scan: UpdateScan<Reg>, bumper: Bumper<Reg, Publish, Frg>) -> Self {
        Self { scan, bumper }
    }
}

/// [`look`], then put the newer images into pull requests and keep what came of it.
pub(super) async fn check_bumping<Reg, Publish, Frg>(
    shared: &Shared,
    upkeep: &Upkeep<Reg, Publish, Frg>,
) where
    Reg: Registry + Sync,
    Publish: Publisher + Sync,
    Frg: Forge + Sync,
{
    let Some(seen) = look(shared, &upkeep.scan).await else {
        return;
    };
    let bumps = upkeep.bumper.bump(&seen.goal, &seen.findings).await;
    // The pins are listed by what the look found; what came of their pull requests is the pull
    // request itself.
    drop(upkeep.bumper.bump_pins(&seen.goal, &seen.pins).await);
    let mut looked = shared.looked();
    *looked = looked.take().map(|kept| kept.with_bumps(bumps));
}

/// [`check_bumping`] once a commit has loaded and then every `interval`, forever.
pub(super) async fn watch_bumping<Reg, Publish, Frg>(
    shared: &Shared,
    upkeep: &Upkeep<Reg, Publish, Frg>,
    interval: Duration,
) -> Infallible
where
    Reg: Registry + Sync,
    Publish: Publisher + Sync,
    Frg: Forge + Sync,
{
    first_commit(shared).await;
    loop {
        check_bumping(shared, upkeep).await;
        tokio::time::sleep(interval).await;
    }
}

/// [`check`] once a commit has loaded and then every `interval`, forever.
pub(super) async fn watch<Reg: Registry + Sync>(
    shared: &Shared,
    scan: &UpdateScan<Reg>,
    interval: Duration,
) -> Infallible {
    first_commit(shared).await;
    loop {
        check(shared, scan).await;
        tokio::time::sleep(interval).await;
    }
}
