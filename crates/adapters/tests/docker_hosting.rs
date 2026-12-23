//! Finding the agent's own container behind a `network_mode: service:` sidecar, and starting the
//! handoff helper, against a fake Engine API.

use std::future::Future;

use aegis_adapters::DockerHosting;
use aegis_application::{BuiltServices, DeployRequest, Hosting, Target};
use aegis_domain::{CommitSha, ProjectName, RepoPath};
use serde_json::{Value, json};

pub mod fake_engine;
pub mod temp_root;
use fake_engine::{FakeEngine, Received, Reply, filters};
use temp_root::TempRoot;

const SIDECAR: &str = "5555555555555555555555555555555555555555555555555555555555555555";
const AGENT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// The description of the sidecar or the agent of the Compose project `aegis-demo`.
#[cfg(test)]
fn described(identifier: &str) -> Value {
    let image = if identifier == SIDECAR {
        "tailscale/tailscale:1"
    } else {
        "agent:1"
    };
    let labels = json!({ "com.docker.compose.project": "aegis-demo" });
    json!({ "Id": identifier, "Config": { "Image": image, "Labels": labels } })
}

/// The containers a list answers: none by name (no helper runs), else the `agents`.
#[cfg(test)]
fn listed(call: &Received, agents: &[&str]) -> Value {
    if filters(call).contains_key("name") {
        return json!([]);
    }
    let each = agents.iter().map(|identifier| json!({ "Id": identifier }));
    Value::Array(each.collect())
}

/// A Docker that knows a tailscale sidecar and the `agents` of `aegis-demo`.
#[cfg(test)]
fn daemon(name: &str, agents: &'static [&'static str]) -> FakeEngine {
    FakeEngine::start(&format!("ho-{name}"), knowing(agents))
}

#[cfg(test)]
fn knowing(agents: &'static [&'static str]) -> impl Fn(&Received) -> Reply + Send + Sync + 'static {
    move |call| answer(call, agents)
}

#[cfg(test)]
fn answer(call: &Received, agents: &[&str]) -> Reply {
    match (call.method.as_str(), call.segments().as_slice()) {
        ("GET", ["containers", "json"]) => Reply::found(listed(call, agents)),
        ("GET", ["containers", identifier, "json"]) => Reply::found(described(identifier)),
        ("POST", ["containers", "create"]) => {
            Reply::Json(201, json!({ "Id": "helper", "Warnings": [] }))
        }
        _ => Reply::empty(),
    }
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

/// A host whose `hostname` mount is the sidecar's, as behind `network_mode: service:tailscale`.
#[cfg(test)]
async fn behind_sidecar(daemon: &FakeEngine, name: &str) -> (DockerHosting, TempRoot) {
    let mounts = format!(
        "1 2 3:4 /var/lib/docker/containers/{SIDECAR}/hostname /etc/hostname rw - ext4 /dev/sda rw"
    );
    let path = TempRoot::new(&format!("mountinfo-{name}"));
    tokio::fs::write(&path, mounts).await.unwrap();
    let hosting = DockerHosting::new("/checkout")
        .on_socket(daemon.socket())
        .reading_mounts(path.to_path_buf());
    (hosting, path)
}

#[cfg(test)]
fn request() -> DeployRequest {
    let project = ProjectName::parse("aegis-demo").unwrap();
    let target = Target::new(project, RepoPath::new("stack").unwrap());
    let commit = CommitSha::new("abcdef1").unwrap();
    DeployRequest::new(target, commit, BuiltServices::default())
}

#[test]
fn an_agent_behind_a_sidecar_runs_the_handoff_in_its_own_image() {
    block_on(async {
        let daemon = daemon("handoff", &[AGENT]);
        let (hosting, _mounts) = behind_sidecar(&daemon, "handoff").await;
        hosting.hand_off(&request()).await.unwrap();
        let calls = daemon.received();
        let create = calls.iter().find(|call| call.path == "/containers/create");
        let create = create.unwrap();
        assert!(create.query.starts_with("name=aegis-handoff-aegis-demo&"));
        assert_eq!(create.body["Image"], "agent:1");
        assert_eq!(create.body["Cmd"][0], "handoff");
        assert_eq!(create.body["HostConfig"]["VolumesFrom"], json!([AGENT]));
        assert_eq!(create.body["HostConfig"]["AutoRemove"], true);
        assert!(
            daemon
                .lines()
                .contains(&"POST /containers/helper/start?".to_owned())
        );
    });
}

#[test]
fn an_agent_behind_a_sidecar_reports_its_compose_project() {
    block_on(async {
        let daemon = daemon("project", &[AGENT]);
        let (hosting, _mounts) = behind_sidecar(&daemon, "project").await;
        let project = hosting.project().await.unwrap();
        assert_eq!(project, Some(ProjectName::parse("aegis-demo").unwrap()));
    });
}

#[test]
fn a_project_without_an_agent_service_refuses_the_handoff() {
    block_on(async {
        let daemon = daemon("missing", &[]);
        let (hosting, _mounts) = behind_sidecar(&daemon, "missing").await;
        assert!(hosting.hand_off(&request()).await.is_err());
    });
}
