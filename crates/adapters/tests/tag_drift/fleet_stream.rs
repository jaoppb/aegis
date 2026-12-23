//! `GET /v1/fleet/changes` over a real socket: who may open it, and which messages each change of
//! the fleet sends.

use aegis_adapters::api::{Operated, serve_controller_for};
use aegis_api::version_1::{FLEET_CHANGES_PATH, FleetChange, PROBLEM_JSON, Problem, ProblemKind};
use aegis_application::{Approvals, OwnNameSource, OwnNames, OwnNamesError};
use aegis_domain::{Login, Logins};
use serde_json::json;

use super::super::*;
use super::{desk_of, fake_tailnet};

/// How long the stream must stay silent before the messages read are all there are; longer than
/// the second the controller waits between batches.
#[cfg(test)]
const QUIET: Duration = Duration::from_millis(1800);

/// Resolves every peer to one identity.
#[cfg(test)]
struct Peer(PeerIdentity);

#[cfg(test)]
impl WhoIs for Peer {
    fn identify(
        &self,
        _peer: &PeerAddress,
    ) -> impl Future<Output = Result<PeerIdentity, WhoIsError>> + Send {
        ready(Ok(self.0.clone()))
    }
}

/// The controller answers to `ctl` and to the loopback address the tests reach it at.
#[cfg(test)]
struct Names;

#[cfg(test)]
impl OwnNameSource for Names {
    fn read(&self) -> impl Future<Output = Result<OwnNames, OwnNamesError>> + Send {
        ready(Ok(OwnNames::of_node(
            Some("ctl.tail1234.ts.net."),
            ["127.0.0.1"],
        )))
    }
}

#[cfg(test)]
fn operator() -> PeerIdentity {
    PeerIdentity::default().with_login(Login::new("ada@example.com").unwrap())
}

#[cfg(test)]
fn tagged_agent() -> PeerIdentity {
    let tag = TailnetTag::new("tag:aegis-agent").unwrap();
    PeerIdentity::new(TailnetTags::new(vec![tag]))
}

/// The whole controller behind its guard, for a peer that is `identity`; where it listens.
#[cfg(test)]
async fn guarded(world: &World, identity: PeerIdentity) -> String {
    drop(rustls::crypto::ring::default_provider().install_default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let operators = Logins::parse_list("ada@example.com").unwrap();
    let callers = Operated::new(Peer(identity), operators, Names);
    let routes = world.hub.grouped(Router::new(), Arc::new(world.poller()));
    tokio::spawn(serve_controller_for(listener, callers, routes));
    url
}

#[cfg(test)]
async fn ask(url: &str, headers: &[(&str, &str)]) -> reqwest::Response {
    let request = reqwest::Client::new().get(format!("{url}{FLEET_CHANGES_PATH}?events=10"));
    let request = headers
        .iter()
        .fold(request, |each, (name, value)| each.header(*name, *value));
    request.send().await.unwrap()
}

#[cfg(test)]
async fn refused_as(answer: reqwest::Response) -> ProblemKind {
    assert_eq!(answer.headers()["content-type"], PROBLEM_JSON);
    let body = answer.text().await.unwrap();
    serde_json::from_str::<Problem>(&body).unwrap().kind()
}

/// An open stream and what of it was read but not yet taken.
#[cfg(test)]
struct Stream {
    answer: reqwest::Response,
    held: String,
}

#[cfg(test)]
impl Stream {
    async fn open(url: &str) -> Self {
        let answer = ask(url, &[]).await;
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(answer.headers()["content-type"], "text/event-stream");
        Self {
            answer,
            held: String::new(),
        }
    }

    async fn next(&mut self) -> FleetChange {
        next_message(self).await
    }

    async fn rest(&mut self) -> Vec<FleetChange> {
        drained(self).await
    }

    async fn read(&mut self) {
        let chunk = self.answer.chunk().await.unwrap().unwrap();
        self.held.push_str(std::str::from_utf8(&chunk).unwrap());
    }
}

/// The first message of `held`, taken from it; keep-alive comments are not messages.
#[cfg(test)]
fn taken(held: &mut String) -> Option<FleetChange> {
    let (frame, rest) = held.split_once("\n\n")?;
    let data = frame.strip_prefix("data: ").map(str::to_owned);
    *held = rest.to_owned();
    data.map_or_else(|| taken(held), |data| serde_json::from_str(&data).ok())
}

/// The next message of `stream`.
#[cfg(test)]
async fn next_message(stream: &mut Stream) -> FleetChange {
    let mut found = taken(&mut stream.held);
    while found.is_none() {
        stream.read().await;
        found = taken(&mut stream.held);
    }
    found.unwrap()
}

/// Every message until none arrives for [`QUIET`].
#[cfg(test)]
async fn drained(stream: &mut Stream) -> Vec<FleetChange> {
    let mut all = Vec::new();
    while let Ok(change) = tokio::time::timeout(QUIET, stream.next()).await {
        all.push(change);
    }
    all
}

/// The fleet of a snapshot.
#[cfg(test)]
fn fleet_of(change: FleetChange) -> Box<ControllerStatus> {
    match change {
        FleetChange::Snapshot { fleet } => Some(fleet),
        _ => None,
    }
    .unwrap()
}

#[cfg(test)]
async fn refuses_origin(url: &str, origin: &str) {
    let foreign = ask(url, &[("origin", origin)]).await;
    assert_eq!(foreign.status(), StatusCode::FORBIDDEN);
    assert_eq!(refused_as(foreign).await, ProblemKind::ForeignOrigin);
}

/// A short name of each message: its kind, and its host when it is about one.
#[cfg(test)]
fn named(changes: &[FleetChange]) -> Vec<String> {
    let name = |change: &FleetChange| match change {
        FleetChange::Snapshot { .. } => "snapshot".to_owned(),
        FleetChange::Host { status, .. } => format!("host {}", status.host()),
        FleetChange::Events { host, .. } => format!("events {host}"),
        FleetChange::Refusals { .. } => "refusals".to_owned(),
        FleetChange::Approvals { .. } => "approvals".to_owned(),
        FleetChange::Served { .. } => "served".to_owned(),
    };
    changes.iter().map(name).collect()
}

/// A world that has loaded its commit and heard from its agent.
#[cfg(test)]
async fn settled(name: &str) -> World {
    let world = world(name).await;
    world.commit(&GOOD).await;
    world.hub.tick(&world.poller()).await;
    world.confirmed("h").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    world
}

/// A world that has loaded its commit and heard from its agent, and the guarded stream of it
/// with its first snapshot read.
#[cfg(test)]
async fn watched(name: &str) -> (World, Stream) {
    let world = settled(name).await;
    let url = guarded(&world, operator()).await;
    let mut stream = Stream::open(&url).await;
    assert_eq!(named(&[stream.next().await]), ["snapshot"]);
    (world, stream)
}

#[test]
fn only_an_operator_under_a_name_and_an_origin_of_the_controller_opens_the_stream() {
    runtime().block_on(async {
        let world = world("stream-guard").await;
        let agent = guarded(&world, tagged_agent()).await;
        let refused = ask(&agent, &[]).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        assert_eq!(refused_as(refused).await, ProblemKind::NotAdmitted);
        let url = guarded(&world, operator()).await;
        let misdirected = ask(&url, &[("host", "evil.example")]).await;
        assert_eq!(misdirected.status(), StatusCode::MISDIRECTED_REQUEST);
        refuses_origin(&url, "http://evil.example").await;
        refuses_origin(&url, "null").await;
        let own = url.clone();
        assert_eq!(
            ask(&url, &[("origin", &own)]).await.status(),
            StatusCode::OK
        );
        Stream::open(&url).await;
    });
}

#[test]
fn the_first_message_is_the_fleet_and_nothing_follows_while_nothing_changes() {
    runtime().block_on(async {
        let (world, mut stream) = watched("stream-first").await;
        assert_eq!(named(&stream.rest().await), Vec::<String>::new());
        let url = guarded(&world, operator()).await;
        let fleet = fleet_of(Stream::open(&url).await.next().await);
        let asked = world.status().await;
        assert_eq!(fleet.hosts(), asked.hosts());
        assert_eq!(fleet.target(), asked.target());
        assert_eq!(fleet.events().len(), asked.events().len());
    });
}

#[test]
fn a_pushed_report_sends_its_host_alone() {
    runtime().block_on(async {
        let (world, mut stream) = watched("stream-host").await;
        let report = StatusReport::new("h", "abc1234", Vec::new());
        assert_eq!(post_report(&world, &report).await, StatusCode::NO_CONTENT);
        let sent = stream.rest().await;
        assert_eq!(named(&sent), ["host h"]);
        let found = sent.into_iter().find_map(|change| match change {
            FleetChange::Host { status, drift } => Some((status, drift)),
            _ => None,
        });
        let (status, drift) = found.unwrap();
        assert_eq!(status.report(), Some(&report));
        assert_eq!(drift, [Drifted::new("h", DriftReason::Behind)]);
    });
}

#[test]
fn a_new_target_is_sent_as_a_snapshot_that_holds_it() {
    runtime().block_on(async {
        let (world, mut stream) = watched("stream-target").await;
        let commit = world.commit(&[("hosts/h/web/note", "x")]).await;
        world.hub.tick(&world.poller()).await;
        let fleet = fleet_of(stream.next().await);
        assert_eq!(fleet.target().unwrap().commit(), commit);
    });
}

#[test]
fn a_tick_that_fails_the_fetch_sends_one_snapshot() {
    runtime().block_on(async {
        let (world, mut stream) = watched("stream-fetch").await;
        tokio::fs::remove_dir_all(world.origin()).await.unwrap();
        world.hub.tick(&world.poller()).await;
        let sent = stream.rest().await;
        assert_eq!(named(&sent), ["snapshot"]);
    });
}

/// Ask for a node of a stack the desired state does not place on `h`.
#[cfg(test)]
async fn refuse(desk: &str) -> StatusCode {
    let wish =
        json!({ "stack": "ghost", "hostname": "ghost", "tags": ["tag:app"], "state": "empty" });
    let call = reqwest::Client::new().post(format!("{desk}/v1/enrollments"));
    call.json(&wish).send().await.unwrap().status()
}

#[test]
fn a_burst_of_refusals_folds_into_messages_at_least_a_second_apart() {
    runtime().block_on(async {
        let (world, mut stream) = watched("stream-burst").await;
        let desk = desk_of(&world.hub).await;
        assert_eq!(refuse(&desk).await, StatusCode::FORBIDDEN);
        assert_eq!(named(&[stream.next().await]), ["refusals"]);
        let started = std::time::Instant::now();
        futures_util::future::join_all((0..4).map(|_| refuse(&desk))).await;
        let second = stream.next().await;
        assert!(started.elapsed() >= Duration::from_millis(700));
        assert_eq!(named(&[second]), ["refusals"]);
        assert_eq!(named(&stream.rest().await), Vec::<String>::new());
    });
}

#[test]
fn approvals_and_the_tailnet_name_send_their_own_parts() {
    runtime().block_on(async {
        let mut world = world("stream-tailnet").await;
        world.hub = Hub::new(&[]).unwrap();
        world.commit(&GOOD).await;
        world.hub.tick(&world.poller()).await;
        let devices =
            json!({ "devices": [{ "id": "1", "hostname": "box", "name": "box.example.ts.net" }] });
        let (_, api) = fake_tailnet(Some(devices.clone())).await;
        let (_, names) = fake_tailnet(Some(devices)).await;
        let url = guarded(&world, operator()).await;
        let mut stream = Stream::open(&url).await;
        stream.next().await;
        world.hub.read_approvals(Approvals::new(api));
        world.hub.read_tailnet(names);
        world.hub.tick(&world.poller()).await;
        let mut sent = named(&stream.rest().await);
        sent.sort();
        assert_eq!(sent, ["approvals", "served"]);
    });
}

#[test]
fn an_idle_stream_sends_a_comment_within_the_keep_alive() {
    runtime().block_on(async {
        let (_world, mut stream) = watched("stream-beat").await;
        let beat = tokio::time::timeout(Duration::from_secs(17), stream.answer.chunk()).await;
        assert_eq!(beat.unwrap().unwrap().unwrap().as_ref(), b":\n\n");
    });
}
