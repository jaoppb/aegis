//! The Docker adapters of removal against a fake Engine API that records every call: a teardown
//! never deletes data, discovery only reads, and a purge deletes only what is labelled as the
//! project's.

use std::os::unix::fs::PermissionsExt;

use aegis_adapters::{DockerCompose, DockerProjects, DockerPurger};
use aegis_application::{Projects, Purger, SafePath, Teardown};
use aegis_domain::{
    ComposeSource, ComposeSummary, HostPath, HostPaths, ImagePins, ImageRef, ProjectName, RepoPath,
    Stack, StackDefinition, StackIdentity, StackKind, StackName, StackPolicy, StackState,
    TailnetNodes, TailnetTags, Tombstone,
};
use serde_json::{Value, json};

pub mod fake_engine;
pub mod temp_root;
use fake_engine::{FakeEngine, Reply, filters, throwaway_reply};
use temp_root::TempRoot;

/// A scratch directory holding a fake `docker-compose` that records its arguments.
#[cfg(test)]
struct Sandbox {
    root: TempRoot,
}

#[cfg(test)]
impl Sandbox {
    async fn new(name: &str) -> Self {
        let root = TempRoot::new(&format!("dr-{name}"));
        tokio::fs::create_dir_all(&root).await.unwrap();
        let script = format!(
            "#!/bin/sh\necho \"ARGS:$*\" >> {log}\nexit 0\n",
            log = root.join("log").display()
        );
        let program = root.join("docker-compose");
        tokio::fs::write(&program, script).await.unwrap();
        let executable = std::fs::Permissions::from_mode(0o755);
        tokio::fs::set_permissions(&program, executable)
            .await
            .unwrap();
        Self { root }
    }

    fn program(&self) -> String {
        self.root.join("docker-compose").display().to_string()
    }

    async fn calls(&self) -> Vec<String> {
        let text = tokio::fs::read_to_string(self.root.join("log"))
            .await
            .unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }
}

/// A container of `project` run from `directory`.
#[cfg(test)]
fn container(identifier: &str, project: &str, directory: &str) -> Value {
    let labels = json!({
        "com.docker.compose.project": project,
        "com.docker.compose.project.working_dir": directory,
    });
    json!({ "Id": identifier, "Labels": labels })
}

#[cfg(test)]
fn volume(name: &str, project: &str) -> Value {
    json!({
        "Name": name,
        "Driver": "local",
        "Mountpoint": "/v",
        "Scope": "local",
        "Options": {},
        "Labels": { "com.docker.compose.project": project },
    })
}

/// A daemon that lists `containers` and `volumes`, removes volumes and runs a container that
/// succeeds.
#[cfg(test)]
fn daemon(name: &str, containers: Vec<Value>, volumes: Vec<Value>) -> FakeEngine {
    FakeEngine::start(&format!("dr-{name}"), move |call| {
        match (call.method.as_str(), call.segments().as_slice()) {
            ("GET", ["containers", "json"]) => Reply::ok(Value::Array(containers.clone())),
            ("GET", ["volumes"]) => Reply::ok(json!({ "Volumes": volumes })),
            ("DELETE", ["volumes", _]) => Reply::empty(),
            _ => throwaway_reply(call, 0, "").unwrap(),
        }
    })
}

#[cfg(test)]
fn projects(daemon: &FakeEngine) -> DockerProjects {
    DockerProjects::new("/checkout/hosts/host").on_socket(daemon.socket())
}

/// The body of the throw-away container the daemon was asked to create.
#[cfg(test)]
fn created(daemon: &FakeEngine) -> Value {
    let calls = daemon.received();
    let create = calls.iter().find(|call| call.path == "/containers/create");
    create.unwrap().body.clone()
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[cfg(test)]
fn tombstone() -> Tombstone {
    tombstone_pinned(ImagePins::none())
}

#[cfg(test)]
fn tombstone_pinned(images: ImagePins) -> Tombstone {
    let policy = StackPolicy::new(
        TailnetNodes::default(),
        TailnetTags::default(),
        StackState::Purged,
    )
    .with_images(images);
    let identity = StackIdentity::new(StackName::new("old").unwrap(), StackKind::Host);
    let source = ComposeSource::new("services: {}\n");
    let definition = StackDefinition::new(policy, source, ComposeSummary::default());
    let stack = Stack::new(identity, definition);
    Tombstone::for_stack(RepoPath::new("hosts/host/old").unwrap(), &stack).unwrap()
}

#[test]
fn taking_a_project_down_never_removes_volumes() {
    runtime().block_on(async {
        let sandbox = Sandbox::new("down").await;
        let compose = DockerCompose::with_program(sandbox.program(), sandbox.root.to_path_buf());
        let project = ProjectName::parse("aegis-old").unwrap();
        compose.down(&project).await.unwrap();
        let calls = sandbox.calls().await;
        assert_eq!(calls, ["ARGS:compose -p aegis-old down"]);
    });
}

#[test]
fn discovery_reads_only_and_lists_projects_under_the_host_directory_with_their_volumes() {
    runtime().block_on(async {
        let containers = vec![
            container("c1", "aegis-old", "/checkout/hosts/host/old"),
            container("c2", "aegis-web", "/checkout/hosts/host/web"),
            container("c3", "aegis-far", "/checkout/hosts/other/far"),
            container("c4", "other", "/somewhere"),
        ];
        let volumes = vec![
            volume("aegis-old_data", "aegis-old"),
            volume("aegis-gone_data", "aegis-gone"),
        ];
        let daemon = daemon("discover", containers, volumes);
        let found = projects(&daemon).leftovers().await.unwrap();
        let names: Vec<String> = found
            .iter()
            .map(|each| each.project().to_string())
            .collect();
        assert_eq!(names, ["aegis-gone", "aegis-old", "aegis-web"]);
        let calls = daemon.received();
        assert!(calls.iter().all(|call| call.method == "GET"));
    });
}

#[test]
fn a_project_with_a_container_outside_the_host_directory_is_not_a_leftover() {
    runtime().block_on(async {
        let containers = vec![
            container("c1", "aegis-mixed", "/checkout/hosts/host/mixed"),
            container("c2", "aegis-mixed", "/elsewhere"),
        ];
        let volumes = vec![volume("aegis-mixed_data", "aegis-mixed")];
        let daemon = daemon("mixed", containers, volumes);
        assert!(projects(&daemon).leftovers().await.unwrap().is_empty());
    });
}

#[test]
fn the_agents_own_container_and_its_project_are_never_leftovers() {
    runtime().block_on(async {
        let containers = vec![container(
            "abcdef123456789",
            "aegis-agent",
            "/checkout/hosts/host/agent",
        )];
        let daemon = daemon("own", containers, Vec::new());
        let projects = projects(&daemon).excluding("abcdef123456");
        assert!(projects.leftovers().await.unwrap().is_empty());
    });
}

#[test]
fn an_empty_own_container_id_excludes_nothing() {
    runtime().block_on(async {
        let containers = vec![container("abc", "aegis-old", "/checkout/hosts/host/old")];
        let daemon = daemon("noown", containers, Vec::new());
        let projects = projects(&daemon).excluding("");
        assert_eq!(projects.leftovers().await.unwrap().len(), 1);
    });
}

#[test]
fn a_purge_removes_only_the_volumes_labelled_with_the_project() {
    runtime().block_on(async {
        let volumes = vec![
            volume("aegis-old_data", "aegis-old"),
            volume("aegis-old_state", "aegis-old"),
        ];
        let daemon = daemon("volumes", Vec::new(), volumes);
        let purger = DockerPurger::with_socket(daemon.socket());
        purger.remove_volumes(&tombstone()).await.unwrap();
        let calls = daemon.received();
        let asked = filters(&calls[0]);
        assert_eq!(asked["label"], ["com.docker.compose.project=aegis-old"]);
        let removed: Vec<&str> = calls[1..].iter().map(|call| call.path.as_str()).collect();
        assert_eq!(
            removed,
            ["/volumes/aegis-old_data", "/volumes/aegis-old_state"]
        );
    });
}

#[test]
fn a_purge_with_no_labelled_volume_removes_nothing() {
    runtime().block_on(async {
        let daemon = daemon("novolumes", Vec::new(), Vec::new());
        DockerPurger::with_socket(daemon.socket())
            .remove_volumes(&tombstone())
            .await
            .unwrap();
        assert_eq!(daemon.received().len(), 1);
    });
}

/// Delete `/srv/data/web` for `tombstone`, and say what container that created.
#[cfg(test)]
async fn deleting(name: &str, tombstone: &Tombstone) -> Value {
    let daemon = daemon(name, Vec::new(), Vec::new());
    let path = HostPath::new("/srv/data/web").unwrap();
    let safe = SafePath::check(&path, &HostPaths::default()).unwrap();
    DockerPurger::with_socket(daemon.socket())
        .remove_path(tombstone, &safe)
        .await
        .unwrap();
    created(&daemon)
}

#[test]
fn a_path_is_deleted_in_a_container_that_walks_it_segment_by_segment() {
    runtime().block_on(async {
        let body = deleting("path", &tombstone()).await;
        assert_eq!(body["HostConfig"]["Binds"], json!(["/:/host"]));
        assert_eq!(body["HostConfig"]["NetworkMode"], "none");
        let command = body["Cmd"].as_array().unwrap();
        assert_eq!(
            command[2..],
            [json!("sh"), json!("/srv/data/web"), json!("/host")]
        );
    });
}

#[test]
fn the_deleting_container_runs_the_tailscale_image_the_stack_is_pinned_to() {
    runtime().block_on(async {
        let image = ImageRef::new("registry.local/tailscale:v9.9.9").unwrap();
        let tombstone = tombstone_pinned(ImagePins::none().with_tailscale(image));
        let body = deleting("pinned-path", &tombstone).await;
        assert_eq!(body["Image"], "registry.local/tailscale:v9.9.9");
    });
}

#[test]
fn the_deleting_container_runs_the_built_in_image_when_nothing_is_pinned() {
    runtime().block_on(async {
        let body = deleting("default-path", &tombstone()).await;
        assert_eq!(body["Image"], aegis_application::TAILSCALE_IMAGE);
    });
}
