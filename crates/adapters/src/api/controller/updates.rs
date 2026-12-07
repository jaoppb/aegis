//! What the controller remembers of its last look at the registries, and `GET /v1/updates`.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aegis_api::version_1::{
    BumpKind, ServiceUpdate, StackBumped, UPDATES_PATH, UpdateKind, UpdateOutcome, UpdateSite,
    UpdatesStatus,
};
use aegis_application::{
    BumpOutcome, Bumper, Bumps, Finding, Findings, Forge, Goal, Publisher, Registry, StackBump,
    UpdateScan, Verdict,
};
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};

use super::Shared;

/// The findings of one look and when it was.
#[derive(Debug)]
pub(super) struct Looked {
    when: Instant,
    findings: Findings,
    bumps: Bumps,
}

impl Looked {
    pub(super) fn now(findings: Findings) -> Self {
        Self {
            when: Instant::now(),
            findings,
            bumps: Bumps::default(),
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
        UpdatesStatus::new(ago, services).with_bumps(bumps)
    }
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

/// The newest good commit and what the registries hold for its services.
struct Seen {
    goal: Goal,
    findings: Findings,
}

/// Look at the registries for the services of the newest good commit and keep what was found.
async fn look<Reg: Registry + Sync>(shared: &Shared, scan: &UpdateScan<Reg>) -> Option<Seen> {
    let goal = shared.book().fleet.goal().cloned()?;
    let findings = scan.scan(goal.outcome().state()).await;
    *shared.looked() = Some(Looked::now(findings.clone()));
    Some(Seen { goal, findings })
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

/// Put the newer sidecar images that the files of `goal` pin under a rule into pull requests.
/// What came of it is the pull request itself; the status of `GET /v1/updates` does not list it.
async fn keep_pins_current<Reg, Publish, Frg>(upkeep: &Upkeep<Reg, Publish, Frg>, goal: &Goal)
where
    Reg: Registry + Sync,
    Publish: Publisher + Sync,
    Frg: Forge + Sync,
{
    let pins = upkeep.scan.scan_pins(goal.outcome().state()).await;
    drop(upkeep.bumper.bump_pins(goal, &pins).await);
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
    keep_pins_current(upkeep, &seen.goal).await;
    let mut looked = shared.looked();
    *looked = looked.take().map(|kept| kept.with_bumps(bumps));
}

/// [`check_bumping`] every `interval`, forever.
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
    loop {
        check_bumping(shared, upkeep).await;
        tokio::time::sleep(interval).await;
    }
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
