//! What the controller announces on its internal channel, part by part: each test asserts the
//! exact set of parts.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

use aegis_adapters::api::{FleetChanges, FleetPart};
use aegis_adapters::tailscale::TailscaleApi;
use aegis_application::{Approvals, Enrolled};
use aegis_domain::TailnetName;
use serde_json::{Value, json};

use super::super::*;
use super::{TAGGED, fake_tailnet, listed, retagging};

/// How long the channel must stay silent before the parts gathered are all there are.
#[cfg(test)]
const QUIET: Duration = Duration::from_millis(500);

/// Every part announced until none arrives for [`QUIET`].
#[cfg(test)]
async fn gathered(changes: &mut FleetChanges) -> BTreeSet<FleetPart> {
    let mut all = BTreeSet::new();
    while let Ok(Some(parts)) = tokio::time::timeout(QUIET, changes.changed()).await {
        all.extend(parts.iter().cloned());
    }
    all
}

/// The parts of the next wait, which must end soon.
#[cfg(test)]
async fn next(changes: &mut FleetChanges) -> BTreeSet<FleetPart> {
    let parts = tokio::time::timeout(Duration::from_secs(5), changes.changed()).await;
    parts.unwrap().unwrap().iter().cloned().collect()
}

/// Wait until `wanted` is announced.
#[cfg(test)]
async fn until_told(changes: &mut FleetChanges, wanted: &FleetPart) {
    while !next(changes).await.contains(wanted) {}
}

#[cfg(test)]
fn set<const COUNT: usize>(parts: [FleetPart; COUNT]) -> BTreeSet<FleetPart> {
    parts.into_iter().collect()
}

#[cfg(test)]
fn host(name: &str) -> FleetPart {
    FleetPart::Host(HostName::new(name).unwrap())
}

#[cfg(test)]
fn events(name: &str) -> FleetPart {
    FleetPart::Events(HostName::new(name).unwrap())
}

/// A world whose controller has no agent, so a look tells nobody to converge.
#[cfg(test)]
async fn unmanned(name: &str) -> World {
    let mut world = world(name).await;
    world.hub = Hub::new(&[]).unwrap();
    world
}

#[test]
fn a_new_target_is_announced_and_the_same_commit_is_silent() {
    runtime().block_on(async {
        let world = unmanned("ann-target").await;
        let mut changes = world.hub.changes();
        world.commit(&GOOD).await;
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([FleetPart::Target]));
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([]));
    });
}

#[test]
fn a_fetch_that_starts_to_fail_is_announced_once() {
    runtime().block_on(async {
        let world = unmanned("ann-fetch").await;
        world.commit(&GOOD).await;
        world.hub.tick(&world.poller()).await;
        let mut changes = world.hub.changes();
        tokio::fs::remove_dir_all(world.origin()).await.unwrap();
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([FleetPart::Target]));
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([]));
    });
}

#[test]
fn a_pushed_report_announces_its_host_and_the_same_report_is_silent() {
    runtime().block_on(async {
        let world = world("ann-report").await;
        let mut changes = world.hub.changes();
        let report = StatusReport::new("h", "abc1234", Vec::new());
        assert_eq!(post_report(&world, &report).await, StatusCode::NO_CONTENT);
        assert_eq!(gathered(&mut changes).await, set([host("h")]));
        assert_eq!(post_report(&world, &report).await, StatusCode::NO_CONTENT);
        assert_eq!(gathered(&mut changes).await, set([]));
    });
}

#[test]
fn a_refused_report_is_silent() {
    runtime().block_on(async {
        let world = world("ann-refused-report").await;
        let mut changes = world.hub.changes();
        let stranger = StatusReport::new("stranger", "abc1234", Vec::new());
        assert_eq!(post_report(&world, &stranger).await, StatusCode::FORBIDDEN);
        let garbled = StatusReport::new("h", "not a commit", Vec::new());
        assert_eq!(post_report(&world, &garbled).await, StatusCode::BAD_REQUEST);
        assert_eq!(gathered(&mut changes).await, set([]));
    });
}

/// The health of an agent that answers only until `broken` is set.
#[cfg(test)]
async fn probed(State(broken): State<Arc<AtomicBool>>) -> Result<Json<Health>, StatusCode> {
    let well = !broken.load(Ordering::SeqCst);
    let health = Json(Health::for_role(Role::Agent));
    well.then_some(health)
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)
}

/// The reconcile answer of the same agent.
#[cfg(test)]
async fn converged(
    State(broken): State<Arc<AtomicBool>>,
    Json(request): Json<ReconcileRequest>,
) -> Result<Json<StatusReport>, StatusCode> {
    let well = !broken.load(Ordering::SeqCst);
    let stack = StackStatus::new("hosts/h/web", StackState::Running, Vec::new());
    let report = Json(StatusReport::new("h", request.commit(), vec![stack]));
    well.then_some(report)
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)
}

/// An agent that answers until `broken` is set, then fails its probe and its reconcile calls.
#[cfg(test)]
async fn breakable_agent(broken: Arc<AtomicBool>) -> BaseUrl {
    let app = Router::new()
        .route(RECONCILIATIONS_PATH, post(converged))
        .route(HEALTH_PATH, get(probed))
        .with_state(broken);
    BaseUrl::new(serve(app).await)
}

#[test]
fn a_reconcile_announces_its_host_and_events_and_a_lost_probe_only_its_host() {
    runtime().block_on(async {
        let broken = Arc::new(AtomicBool::new(false));
        let agent = breakable_agent(Arc::clone(&broken)).await;
        let world = world_over("ann-reconcile", Arc::default(), agent).await;
        world.commit(&GOOD).await;
        let mut changes = world.hub.changes();
        world.hub.tick(&world.poller()).await;
        let answered = set([FleetPart::Target, host("h"), events("h")]);
        assert_eq!(gathered(&mut changes).await, answered);
        broken.store(true, Ordering::SeqCst);
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([host("h")]));
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([events("h")]));
    });
}

#[test]
fn a_failing_reconcile_announces_its_host_once_and_its_events_each_time() {
    runtime().block_on(async {
        let agent = breakable_agent(Arc::new(AtomicBool::new(true))).await;
        let world = world_over("ann-failing", Arc::default(), agent).await;
        world.commit(&GOOD).await;
        let mut changes = world.hub.changes();
        world.hub.tick(&world.poller()).await;
        let failed = set([FleetPart::Target, host("h"), events("h")]);
        assert_eq!(gathered(&mut changes).await, failed);
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([events("h")]));
    });
}

#[test]
fn an_announced_event_can_be_read() {
    runtime().block_on(async {
        let world = world("ann-stored").await;
        world.commit(&GOOD).await;
        let mut changes = world.hub.changes();
        world.hub.tick(&world.poller()).await;
        until_told(&mut changes, &events("h")).await;
        assert_eq!(world.status().await.events().len(), 1);
    });
}

/// A desk that mints a key for anybody who is let through.
#[cfg(test)]
struct Desk;

#[cfg(test)]
impl SidecarEnroller for Desk {
    fn enroll(
        &self,
        _request: &EnrollmentRequest,
    ) -> impl Future<Output = Result<Grant, EnrollError>> + Send {
        let tailnet = TailnetName::new("example.ts.net").unwrap();
        let key = aegis_application::AuthKey::new("tskey-minted");
        ready(Ok(Grant::new(tailnet, Enrolled::Minted(key))))
    }
}

/// Ask for a node of a stack the desired state does not place on `h`.
#[cfg(test)]
async fn refused_enrolment(desk: &str) -> StatusCode {
    let wish =
        json!({ "stack": "ghost", "hostname": "ghost", "tags": ["tag:app"], "state": "empty" });
    let call = reqwest::Client::new().post(format!("{desk}/v1/enrollments"));
    call.json(&wish).send().await.unwrap().status()
}

#[cfg(test)]
async fn desk_of(hub: &Hub) -> String {
    let desk = enroll_routes(Desk, hub.binding());
    serve(desk.layer(Extension(agent_of("h")))).await
}

/// A world that has loaded its commit and heard from its agent, with an enrolment desk.
#[cfg(test)]
async fn settled(name: &str) -> World {
    let world = world(name).await;
    world.commit(&GOOD).await;
    let mut changes = world.hub.changes();
    world.hub.tick(&world.poller()).await;
    gathered(&mut changes).await;
    world
}

#[test]
fn every_refusal_is_announced_and_ages_never_are() {
    runtime().block_on(async {
        let world = settled("ann-refusal").await;
        let desk = desk_of(&world.hub).await;
        let mut changes = world.hub.changes();
        assert_eq!(refused_enrolment(&desk).await, StatusCode::FORBIDDEN);
        assert_eq!(gathered(&mut changes).await, set([FleetPart::Refusals]));
        assert_eq!(refused_enrolment(&desk).await, StatusCode::FORBIDDEN);
        assert_eq!(gathered(&mut changes).await, set([FleetPart::Refusals]));
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert_eq!(gathered(&mut changes).await, set([]));
    });
}

/// A stack that offers an exit node, which the tailnet of [`waiting`] has not approved.
#[cfg(test)]
const EXIT: [(&str, &str); 2] = [
    ("hosts/h/web/compose.yaml", COMPOSE),
    (
        "hosts/h/web/aegis.toml",
        "tags = [\"tag:app\"]\n[nodes.gate]\nexit_node = true\n",
    ),
];

#[cfg(test)]
fn waiting() -> Value {
    json!({ "devices": [{
        "id": "1", "hostname": "gate", "tags": ["tag:app"],
        "advertisedRoutes": ["0.0.0.0/0", "::/0"], "enabledRoutes": [],
    }]})
}

#[cfg(test)]
fn approvals_reader(api: TailscaleApi) -> Approvals<TailscaleApi> {
    Approvals::new(api)
}

#[test]
fn a_tick_reads_the_approvals_without_a_fleet_request_and_reuses_the_reading() {
    runtime().block_on(async {
        let world = unmanned("ann-approvals").await;
        world.commit(&EXIT).await;
        let (tailnet, api) = fake_tailnet(Some(waiting())).await;
        world.hub.read_approvals(approvals_reader(api));
        let mut changes = world.hub.changes();
        world.hub.tick(&world.poller()).await;
        let first = set([FleetPart::Target, FleetPart::Approvals]);
        assert_eq!(gathered(&mut changes).await, first);
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([]));
        assert_eq!(*tailnet.reads.lock().unwrap(), 1);
    });
}

#[test]
fn tag_drift_announces_the_hosts_whose_entries_change() {
    runtime().block_on(async {
        let world = unmanned("ann-tags").await;
        world.commit(&TAGGED).await;
        let tailnet = retagging(&world.hub, listed("tag:admin", "tag:app")).await;
        let mut changes = world.hub.changes();
        world.hub.tick(&world.poller()).await;
        assert_eq!(
            gathered(&mut changes).await,
            set([FleetPart::Target, host("h")])
        );
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([]));
        *tailnet.list.lock().unwrap() = Some(listed("tag:ops", "tag:app"));
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([host("h")]));
        *tailnet.list.lock().unwrap() = Some(listed("tag:app", "tag:app"));
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([host("h")]));
    });
}

#[test]
fn the_tick_that_learns_the_tailnet_name_announces_what_is_served() {
    runtime().block_on(async {
        let world = unmanned("ann-served").await;
        world.commit(&GOOD).await;
        let named =
            json!({ "devices": [{ "id": "1", "hostname": "box", "name": "box.example.ts.net" }] });
        let (_, api) = fake_tailnet(Some(named)).await;
        world.hub.read_tailnet(api);
        let mut changes = world.hub.changes();
        world.hub.tick(&world.poller()).await;
        let learned = set([FleetPart::Target, FleetPart::Served]);
        assert_eq!(gathered(&mut changes).await, learned);
        world.hub.tick(&world.poller()).await;
        assert_eq!(gathered(&mut changes).await, set([]));
    });
}

#[test]
fn changes_that_pile_up_fold_into_one_set() {
    runtime().block_on(async {
        let world = settled("ann-fold").await;
        let desk = desk_of(&world.hub).await;
        let mut changes = world.hub.changes();
        refused_enrolment(&desk).await;
        refused_enrolment(&desk).await;
        assert_eq!(next(&mut changes).await, set([FleetPart::Refusals]));
        refused_enrolment(&desk).await;
        let report = StatusReport::new("h", "abc1234", Vec::new());
        post_report(&world, &report).await;
        let both = set([host("h"), FleetPart::Refusals]);
        assert_eq!(next(&mut changes).await, both);
        assert_eq!(gathered(&mut changes).await, set([]));
    });
}

#[test]
fn a_subscription_tells_only_what_changed_after_it_was_made() {
    runtime().block_on(async {
        let world = world("ann-late").await;
        let mut early = world.hub.changes();
        let report = StatusReport::new("h", "abc1234", Vec::new());
        post_report(&world, &report).await;
        let mut late = world.hub.changes();
        assert_eq!(gathered(&mut early).await, set([host("h")]));
        assert_eq!(gathered(&mut late).await, set([]));
    });
}

#[test]
fn a_wait_on_a_controller_that_is_gone_ends() {
    runtime().block_on(async {
        let hub = Hub::new(&[]).unwrap();
        let mut changes = hub.changes();
        drop(hub);
        let ended = tokio::time::timeout(QUIET, changes.changed()).await;
        assert_eq!(ended.unwrap(), None);
    });
}
