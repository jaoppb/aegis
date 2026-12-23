//! The web pages the fleet lists for the target's stacks, with a fake Tailscale API naming the
//! tailnet.

use aegis_api::version_1::{Served, ServedNode, ServedRoute};
use serde_json::{Value, json};

use super::super::*;
use super::fake_tailnet;

/// A device that names the tailnet `example.ts.net`.
#[cfg(test)]
fn named() -> Value {
    json!({ "devices": [{ "id": "1", "hostname": "box", "name": "box.example.ts.net" }] })
}

#[cfg(test)]
const WEB: &str = "tags = [\"tag:app\"]\n[nodes.monitoring]\nroutes = [\n  \
    { path = \"/grafana\", service = \"web\", port = 80 },\n  \
    { service = \"web\", port = 81 },\n]\n";

#[cfg(test)]
const UNSERVED: &str = "tags = [\"tag:app\"]\n[nodes.shares]\njoin = [\"web\"]\n\
    [nodes.gate]\nexit_node = true\n";

#[cfg(test)]
const PURGED: &str = "tags = [\"tag:app\"]\n[lifecycle]\nstate = \"purged\"\n\
    [nodes.gone]\nroutes = [{ service = \"web\", port = 80 }]\n";

#[cfg(test)]
const REJECTED: &str =
    "tags = [\"tag:app\"]\n[nodes.bad]\nroutes = [{ service = \"nothing\", port = 80 }]\n";

#[cfg(test)]
const FILES: [(&str, &str); 8] = [
    ("hosts/h/web/compose.yaml", COMPOSE),
    ("hosts/h/web/aegis.toml", WEB),
    ("hosts/h/shares/compose.yaml", COMPOSE),
    ("hosts/h/shares/aegis.toml", UNSERVED),
    ("hosts/h/gone/compose.yaml", COMPOSE),
    ("hosts/h/gone/aegis.toml", PURGED),
    ("hosts/h/bad/compose.yaml", COMPOSE),
    ("hosts/h/bad/aegis.toml", REJECTED),
];

#[cfg(test)]
fn route(path: &str, url: &str) -> Served {
    let place = ServedNode::new("h", "hosts/h/web", "monitoring");
    Served::new(place, ServedRoute::new("web", path, url))
}

#[cfg(test)]
fn routes() -> [Served; 2] {
    [
        route("/grafana", "https://monitoring.example.ts.net/grafana"),
        route("/", "https://monitoring.example.ts.net/"),
    ]
}

#[test]
fn each_route_of_an_active_stack_is_served_under_the_learned_tailnet() {
    runtime().block_on(async {
        let world = world("served").await;
        world.commit(&FILES).await;
        let (_, api) = fake_tailnet(Some(named())).await;
        world.hub.read_tailnet(api);
        world.hub.tick(&world.poller()).await;
        let status = world.status().await;
        assert_eq!(status.served(), routes());
        assert_eq!(status.target().unwrap().rejected().len(), 1);
    });
}

#[test]
fn nothing_is_served_until_a_later_look_learns_the_tailnet_and_the_fleet_never_asks() {
    runtime().block_on(async {
        let world = world("servedlater").await;
        world.commit(&FILES).await;
        let (tailnet, api) = fake_tailnet(None).await;
        world.hub.read_tailnet(api);
        world.hub.tick(&world.poller()).await;
        let asked = *tailnet.reads.lock().unwrap();
        assert_eq!(world.status().await.served(), []);
        assert_eq!(*tailnet.reads.lock().unwrap(), asked);
        *tailnet.list.lock().unwrap() = Some(named());
        world.hub.tick(&world.poller()).await;
        assert_eq!(world.status().await.served(), routes());
    });
}

#[test]
fn an_agent_is_served_no_route() {
    runtime().block_on(async {
        let world = world("servedagent").await;
        world.commit(&FILES).await;
        let (_, api) = fake_tailnet(Some(named())).await;
        world.hub.read_tailnet(api);
        world.hub.tick(&world.poller()).await;
        let agent = ApiClient::new(BaseUrl::new(&world.url)).unwrap();
        assert_eq!(agent.controller_status().await.unwrap().served(), []);
    });
}
