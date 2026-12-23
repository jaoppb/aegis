//! The rejoin adapter against a fake Engine API that lists and describes fixed containers.

use aegis_adapters::DockerRejoin;
use aegis_application::Rejoin;
use aegis_domain::{NodeLabel, ProjectName, ServiceName, StackName, TailnetNode};
use serde_json::{Value, json};

pub mod fake_engine;
pub mod temp_root;
use fake_engine::{FakeEngine, Reply, container, containers_reply};

const SIDECAR: &str = "aaaa";
const OLD: &str = "2026-11-29T21:00:00.5Z";
const NEW: &str = "2026-11-29T21:05:00.25Z";

/// A daemon that lists and describes `containers` and restarts any of them.
#[cfg(test)]
fn fake(name: &str, containers: Vec<Value>) -> FakeEngine {
    FakeEngine::start(&format!("rj-{name}"), move |call| {
        containers_reply(call, &containers).unwrap_or_else(Reply::empty)
    })
}

#[cfg(test)]
fn line(fields: [&str; 4]) -> Value {
    let [identifier, service, network, started] = fields;
    let more = json!({
        "HostConfig": { "NetworkMode": network },
        "State": { "StartedAt": started },
    });
    container(identifier, service, "running", &more)
}

#[cfg(test)]
fn sidecar(started: &str) -> Value {
    line([SIDECAR, "tailscale-sharefile", "bridge", started])
}

#[cfg(test)]
fn project() -> ProjectName {
    ProjectName::for_stack(&StackName::new("sharefile").unwrap()).unwrap()
}

#[cfg(test)]
fn node() -> TailnetNode {
    TailnetNode::new(NodeLabel::new("sharefile").unwrap())
}

#[cfg(test)]
fn node_via_vpn() -> TailnetNode {
    node().with_via(ServiceName::new("gluetun").unwrap())
}

/// The requests a rejoin of `node` makes to a daemon running `containers`.
#[cfg(test)]
async fn rejoin_of(name: &str, containers: Vec<Value>, node: &TailnetNode) -> String {
    let daemon = fake(name, containers);
    let docker = DockerRejoin::with_socket(daemon.socket());
    docker.rejoin(&project(), node).await.unwrap();
    daemon.lines().join("\n")
}

#[cfg(test)]
async fn rejoin(name: &str, containers: &[Value]) -> String {
    rejoin_of(name, containers.to_vec(), &node()).await
}

#[cfg(test)]
fn restarted(identifier: &str) -> String {
    format!("POST /containers/{identifier}/restart?")
}

#[test]
fn a_service_started_before_its_sidecar_restarted_is_restarted() {
    runtime().block_on(async {
        let joined = line(["bbbb", "nfs", "container:aaaa", OLD]);
        let ran = rejoin("stale", &[sidecar(NEW), joined]).await;
        assert!(ran.contains(&restarted("bbbb")), "{ran}");
        assert!(
            ran.contains("com.docker.compose.project=aegis-sharefile"),
            "{ran}"
        );
    });
}

#[test]
fn a_service_started_after_its_sidecar_is_left_alone() {
    runtime().block_on(async {
        let joined = line(["bbbb", "nfs", "container:aaaa", NEW]);
        let ran = rejoin("fresh", &[sidecar(OLD), joined]).await;
        assert!(!ran.contains("restart"), "{ran}");
    });
}

#[test]
fn a_start_with_a_fraction_is_later_than_the_same_second_without_one() {
    runtime().block_on(async {
        let sidecar = sidecar("2026-11-29T21:00:00Z");
        let joined = line(["bbbb", "nfs", "container:aaaa", "2026-11-29T21:00:00.5Z"]);
        let ran = rejoin("fraction", &[sidecar, joined]).await;
        assert!(!ran.contains("restart"), "{ran}");
    });
}

#[test]
fn a_shorter_fraction_is_compared_by_value_not_by_text() {
    runtime().block_on(async {
        let sidecar = sidecar("2026-11-29T21:00:00.12Z");
        let joined = line(["bbbb", "nfs", "container:aaaa", "2026-11-29T21:00:00.1Z"]);
        let ran = rejoin("shorter", &[sidecar, joined]).await;
        assert!(ran.contains(&restarted("bbbb")), "{ran}");
    });
}

#[test]
fn a_service_that_started_at_the_same_instant_as_its_sidecar_is_left_alone() {
    runtime().block_on(async {
        let joined = line(["bbbb", "nfs", "container:aaaa", NEW]);
        let ran = rejoin("equal", &[sidecar(NEW), joined]).await;
        assert!(!ran.contains("restart"), "{ran}");
    });
}

#[test]
fn every_stale_service_is_restarted() {
    runtime().block_on(async {
        let first = line(["bbbb", "nfs", "container:aaaa", OLD]);
        let second = line(["cccc", "timemachine", "container:aaaa", OLD]);
        let ran = rejoin("several", &[sidecar(NEW), first, second]).await;
        assert!(ran.contains(&restarted("bbbb")), "{ran}");
        assert!(ran.contains(&restarted("cccc")), "{ran}");
    });
}

#[test]
fn a_project_without_the_sidecar_restarts_nothing() {
    runtime().block_on(async {
        let joined = line(["bbbb", "nfs", "container:aaaa", OLD]);
        let ran = rejoin("missing", &[joined]).await;
        assert!(!ran.contains("restart"), "{ran}");
    });
}

#[test]
fn a_container_without_a_service_is_skipped() {
    runtime().block_on(async {
        let joined = line(["bbbb", "nfs", "container:aaaa", OLD]);
        let unnamed = json!({ "Id": "eeee" });
        let ran = rejoin("unnamed", &[sidecar(NEW), unnamed, joined]).await;
        assert!(ran.contains(&restarted("bbbb")), "{ran}");
    });
}

#[test]
fn a_container_that_joins_something_else_is_never_restarted() {
    runtime().block_on(async {
        let other = line(["bbbb", "web", "container:cccc", OLD]);
        let bridged = line(["dddd", "db", "bridge", OLD]);
        let ran = rejoin("other", &[sidecar(NEW), other, bridged]).await;
        assert!(!ran.contains("restart"), "{ran}");
    });
}

#[test]
fn a_sidecar_started_before_its_vpn_service_restarted_is_restarted() {
    runtime().block_on(async {
        let vpn = line(["aaaa", "gluetun", "bridge", NEW]);
        let joined = line(["bbbb", "tailscale-sharefile", "container:aaaa", OLD]);
        let ran = rejoin_of("vpn", vec![vpn, joined], &node_via_vpn()).await;
        assert!(ran.contains(&restarted("bbbb")), "{ran}");
    });
}

#[test]
fn a_docker_failure_is_an_error() {
    runtime().block_on(async {
        let docker = DockerRejoin::with_socket("/nonexistent/docker.sock");
        assert!(docker.rejoin(&project(), &node()).await.is_err());
    });
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}
