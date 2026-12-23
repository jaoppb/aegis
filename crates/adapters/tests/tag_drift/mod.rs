//! Tag drift and retagging through the controller, against a fake Tailscale API.

use std::sync::{Arc, Mutex};

use aegis_adapters::tailscale::{ClientId, ClientSecret, OAuthCredentials, TailscaleApi};
use aegis_application::{Enrolled, Tagging};
use aegis_domain::TailnetName;
use axum::extract::Path;
use serde_json::{Value, json};

use super::*;

#[cfg(test)]
mod fleet_changes;
#[cfg(test)]
mod fleet_stream;
#[cfg(test)]
mod served;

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

/// An enrolment desk of `hub` for the agent of `h`; where it listens.
#[cfg(test)]
async fn desk_of(hub: &Hub) -> String {
    let desk = enroll_routes(Desk, hub.binding());
    serve(desk.layer(Extension(agent_of("h")))).await
}

/// A tailnet whose devices are `list`, and the bodies of the retags it took.
#[cfg(test)]
#[derive(Clone)]
struct Tailnet {
    list: Arc<Mutex<Option<Value>>>,
    retags: Arc<Mutex<Vec<String>>>,
    reads: Arc<Mutex<usize>>,
}

#[cfg(test)]
async fn token() -> Json<Value> {
    Json(json!({ "access_token": "token" }))
}

#[cfg(test)]
async fn devices(State(tailnet): State<Tailnet>) -> Result<Json<Value>, StatusCode> {
    let mut reads = tailnet.reads.lock().unwrap();
    *reads = reads.saturating_add(1);
    drop(reads);
    let list = tailnet.list.lock().unwrap().clone();
    list.map(Json).ok_or(StatusCode::INTERNAL_SERVER_ERROR)
}

#[cfg(test)]
async fn set_tags(
    State(tailnet): State<Tailnet>,
    Path(device): Path<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    tailnet
        .retags
        .lock()
        .unwrap()
        .push(format!("{device} {body}"));
    Json(json!({}))
}

/// A fake tailnet that holds `list`, or cannot be read when it holds none, and a client of it.
#[cfg(test)]
async fn fake_tailnet(list: Option<Value>) -> (Tailnet, TailscaleApi) {
    let tailnet = Tailnet {
        list: Arc::new(Mutex::new(list)),
        retags: Arc::default(),
        reads: Arc::default(),
    };
    let app = Router::new()
        .route("/api/v2/oauth/token", post(token))
        .route("/api/v2/tailnet/-/devices", get(devices))
        .route("/api/v2/device/{device}/tags", post(set_tags))
        .with_state(tailnet.clone());
    let base = BaseUrl::new(serve(app).await);
    let credentials = OAuthCredentials::new(ClientId::new("c"), ClientSecret::new("s"));
    let api = TailscaleApi::with_base(base, credentials).unwrap();
    (tailnet, api)
}

/// Make `hub` retag the devices of a fake tailnet that holds `list`, within `tag:app,tag:web`.
#[cfg(test)]
async fn retagging(hub: &Hub, list: Value) -> Tailnet {
    let (tailnet, api) = fake_tailnet(Some(list)).await;
    let allowed = TailnetTags::parse_list("tag:app,tag:web").unwrap();
    hub.retag_with(Tagging::new(api, allowed));
    tailnet
}

#[cfg(test)]
const TAGGED: [(&str, &str); 4] = [
    ("hosts/h/web/compose.yaml", COMPOSE),
    (
        "hosts/h/web/aegis.toml",
        "tags = [\"tag:app\"]\n[nodes.web]\njoin = [\"web\"]\n",
    ),
    ("hosts/g/data/compose.yaml", COMPOSE),
    (
        "hosts/g/data/aegis.toml",
        "tags = [\"tag:app\"]\n[nodes.data]\njoin = [\"web\"]\n",
    ),
];

#[cfg(test)]
fn listed(web: &str, data: &str) -> Value {
    json!({ "devices": [
        { "id": "1", "hostname": "web", "tags": [web] },
        { "id": "2", "hostname": "data", "tags": [data] },
    ]})
}

/// The entry of the node `name` of the stack called like it, left with the tag `actual`.
#[cfg(test)]
fn left(host: &str, name: &str, actual: &str) -> Drifted {
    Drifted::new(host, DriftReason::TagsNotAllowed)
        .of_stack(format!("hosts/{host}/{name}"))
        .of_node(name)
        .with_tags(vec!["tag:app".to_owned()], vec![actual.to_owned()])
}

#[cfg(test)]
fn tag_entries(status: &ControllerStatus) -> Vec<Drifted> {
    let tagged = status.drift().iter().filter(|each| each.node().is_some());
    tagged.cloned().collect()
}

#[test]
fn a_tick_retags_a_drifted_device_to_the_tags_of_the_target() {
    runtime().block_on(async {
        let world = world("retag").await;
        world.commit(&TAGGED).await;
        let tailnet = retagging(&world.hub, listed("tag:web", "tag:app")).await;
        world.hub.tick(&world.poller()).await;
        assert_eq!(
            tailnet.retags.lock().unwrap().as_slice(),
            [r#"1 {"tags":["tag:app"]}"#]
        );
        assert_eq!(tag_entries(&world.status().await), []);
    });
}

#[test]
fn a_node_left_with_other_tags_is_drift_for_an_operator_and_for_its_own_agent_only() {
    runtime().block_on(async {
        let world = world("tagdrift").await;
        world.commit(&TAGGED).await;
        let tailnet = retagging(&world.hub, listed("tag:admin", "tag:ops")).await;
        world.hub.tick(&world.poller()).await;
        let (data, web) = (left("g", "data", "tag:ops"), left("h", "web", "tag:admin"));
        assert_eq!(tag_entries(&world.status().await), [data, web.clone()]);
        let agent = ApiClient::new(BaseUrl::new(&world.url)).unwrap();
        let own = agent.controller_status().await.unwrap();
        assert_eq!(tag_entries(&own), [web]);
        assert_eq!(tailnet.retags.lock().unwrap().len(), 0);
    });
}

#[test]
fn a_device_list_that_cannot_be_read_keeps_the_entries_of_the_last_pass() {
    runtime().block_on(async {
        let world = world("tagunread").await;
        world.commit(&TAGGED).await;
        let tailnet = retagging(&world.hub, listed("tag:admin", "tag:app")).await;
        world.hub.tick(&world.poller()).await;
        *tailnet.list.lock().unwrap() = None;
        world.hub.tick(&world.poller()).await;
        let kept = left("h", "web", "tag:admin");
        assert_eq!(tag_entries(&world.status().await), [kept]);
    });
}
