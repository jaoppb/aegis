//! The containers adapter against a fake `docker` executable that lists and inspects fixed
//! containers and records every call and every override it is given.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use aegis_adapters::DockerContainers;
use aegis_application::{
    Applied, BuiltServices, Containers, DeployRequest, Health, ImageReference, Images,
    Interruptions, Reason, ServiceImage, ServiceStates, Target,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, ServiceName, StackName};

/// A fake `docker` that answers `ps` with one id, `inspect` with `lines`, and logs every call and
/// the standard input of `compose`.
#[cfg(test)]
async fn fake(name: &str, lines: &[&str]) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("aegis-boxes-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&root).await.ok();
    tokio::fs::create_dir_all(root.join("stack")).await.unwrap();
    let inspected = root.join("inspect");
    tokio::fs::write(&inspected, lines.join("\n"))
        .await
        .unwrap();
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> {log}\ncase \"$1\" in\n  ps) echo aaaa ;;\n  inspect) cat {inspected} ;;\n  compose) cat >> {log} ;;\nesac\n",
        log = root.join("log").display(),
        inspected = inspected.display()
    );
    let program = root.join("docker");
    tokio::fs::write(&program, script).await.unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    tokio::fs::set_permissions(&program, executable)
        .await
        .unwrap();
    (root, program)
}

#[cfg(test)]
fn project() -> ProjectName {
    ProjectName::for_stack(&StackName::new("agent").unwrap()).unwrap()
}

#[cfg(test)]
fn commit() -> CommitSha {
    CommitSha::new("abcdef1").unwrap()
}

#[cfg(test)]
async fn health_of(name: &str, lines: &[&str]) -> Health {
    let (root, program) = fake(name, lines).await;
    let boxes = DockerContainers::with_runner(
        program.to_string_lossy(),
        &root,
        aegis_adapters::TokioRunner::default(),
    );
    boxes.health(&project()).await.unwrap()
}

#[test]
fn running_containers_with_passing_checks_are_healthy() {
    block_on(async {
        let lines = [
            "tailscale|ts:1|running|healthy|0",
            "agent|agent:2|running|none|0",
        ];
        assert_eq!(health_of("healthy", &lines).await, Health::Healthy);
    });
}

#[test]
fn a_container_still_starting_is_pending() {
    block_on(async {
        let lines = [
            "tailscale|ts:1|running|starting|0",
            "agent|agent:2|running|none|0",
        ];
        assert_eq!(health_of("pending", &lines).await, Health::Pending);
    });
}

#[test]
fn a_container_left_created_fails_the_upgrade_naming_the_service() {
    block_on(async {
        let lines = ["agent|agent:2|created|none|0"];
        let health = health_of("created", &lines).await;
        let named = Health::Failed(Reason::new(&"agent is created"));
        assert_eq!(health, named);
    });
}

#[test]
fn a_restarting_container_fails_the_upgrade() {
    block_on(async {
        let lines = ["agent|agent:2|restarting|none|0"];
        assert!(matches!(
            health_of("restarting", &lines).await,
            Health::Failed(_)
        ));
    });
}

#[test]
fn an_unhealthy_check_fails_the_upgrade() {
    block_on(async {
        let lines = ["tailscale|ts:1|running|unhealthy|0"];
        assert!(matches!(
            health_of("unhealthy", &lines).await,
            Health::Failed(_)
        ));
    });
}

#[test]
fn images_are_read_per_service() {
    block_on(async {
        let (root, program) = fake("images", &["agent|agent:2|running|none|0"]).await;
        let runner = aegis_adapters::TokioRunner::default();
        let boxes = DockerContainers::with_runner(program.to_string_lossy(), &root, runner);
        let images = boxes.images(&project()).await.unwrap();
        let service = ServiceName::new("agent").unwrap();
        let expected = ServiceImage::new(service, ImageReference::new("agent:2"));
        assert_eq!(images, Images::new(vec![expected]));
    });
}

#[test]
fn pinning_brings_the_stack_up_with_an_override_of_the_old_images() {
    block_on(async {
        let (root, program) = fake("pin", &[]).await;
        let runner = aegis_adapters::TokioRunner::default();
        let boxes = DockerContainers::with_runner(program.to_string_lossy(), &root, runner);
        let target = Target::new(project(), RepoPath::new("stack").unwrap());
        let commit = CommitSha::new("abcdef1").unwrap();
        let request = DeployRequest::new(target, commit, BuiltServices::default());
        let service = ServiceName::new("agent").unwrap();
        let before = Images::new(vec![ServiceImage::new(
            service,
            ImageReference::new("agent:1"),
        )]);
        boxes.pin(&request, &before).await.unwrap();
        let log = tokio::fs::read_to_string(root.join("log")).await.unwrap();
        assert!(log.contains("compose -p aegis-agent -f compose.yaml -f - up -d"));
        assert!(log.contains("services:\n  agent:\n    image: \"agent:1\""));
    });
}

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
async fn applied_of(name: &str, lines: &[&str]) -> Applied {
    let (root, program) = fake(name, lines).await;
    let boxes = DockerContainers::with_runner(
        program.to_string_lossy(),
        &root,
        aegis_adapters::TokioRunner::default(),
    );
    boxes.applied(&project(), &commit()).await.unwrap()
}

#[test]
fn a_container_left_created_means_the_apply_was_cut_off() {
    block_on(async {
        let lines = [
            "tailscale|ts:1|running|healthy|0",
            "agent|agent:2|created|none|0",
        ];
        assert_eq!(
            applied_of("cut-created", &lines).await,
            Applied::Interrupted
        );
    });
}

#[test]
fn a_stopped_container_means_the_apply_was_cut_off() {
    block_on(async {
        let lines = [
            "agent|agent:1|exited|none|0",
            "tailscale|ts:1|running|healthy|0",
        ];
        assert_eq!(applied_of("cut-exited", &lines).await, Applied::Interrupted);
    });
}

#[test]
fn running_containers_mean_the_apply_reached_its_end() {
    block_on(async {
        let lines = [
            "agent|agent:2|running|none|0",
            "tailscale|ts:1|running|starting|0",
        ];
        assert_eq!(applied_of("whole", &lines).await, Applied::Complete);
    });
}

#[test]
fn a_project_without_containers_has_nothing_to_recover() {
    block_on(async {
        assert_eq!(applied_of("empty", &[]).await, Applied::Complete);
    });
}

#[cfg(test)]
async fn applied_with_record(name: &str, recorded: Option<&str>, desired: &str) -> Applied {
    let (root, program) = fake(name, &["agent|agent:2|running|none|0"]).await;
    let markers = aegis_adapters::Markers::new(root.join("state"));
    if let Some(sha) = recorded {
        markers
            .record_applied(&project(), &CommitSha::new(sha).unwrap())
            .await;
    }
    let boxes = DockerContainers::with_runner(
        program.to_string_lossy(),
        &root,
        aegis_adapters::TokioRunner::default(),
    )
    .with_markers(markers);
    let desired = CommitSha::new(desired).unwrap();
    boxes.applied(&project(), &desired).await.unwrap()
}

#[test]
fn running_containers_applied_from_another_commit_are_behind() {
    block_on(async {
        let applied = applied_with_record("behind", Some("1111111"), "2222222").await;
        assert_eq!(applied, Applied::Behind);
    });
}

#[test]
fn running_containers_applied_from_the_desired_commit_are_complete() {
    block_on(async {
        let applied = applied_with_record("same", Some("2222222"), "2222222").await;
        assert_eq!(applied, Applied::Complete);
    });
}

#[test]
fn a_lost_record_does_not_make_running_containers_behind() {
    block_on(async {
        let applied = applied_with_record("lost", None, "2222222").await;
        assert_eq!(applied, Applied::Complete);
    });
}

#[test]
fn a_commit_that_was_rolled_back_is_not_applied_again_by_recovery() {
    block_on(async {
        let (root, program) = fake("rolled", &["agent|agent:2|running|none|0"]).await;
        let markers = aegis_adapters::Markers::new(root.join("state"));
        let old = CommitSha::new("1111111").unwrap();
        let new = CommitSha::new("2222222").unwrap();
        markers.record_applied(&project(), &old).await;
        let held =
            aegis_adapters::Marker::new(project(), new.clone(), aegis_adapters::Kind::Rollback);
        markers.write(&held).await;
        let runner = aegis_adapters::TokioRunner::default();
        let boxes = DockerContainers::with_runner(program.to_string_lossy(), &root, runner)
            .with_markers(markers);
        assert_eq!(
            boxes.applied(&project(), &new).await.unwrap(),
            Applied::Complete
        );
    });
}

#[test]
fn the_service_states_name_each_container_and_its_exit_code() {
    block_on(async {
        let lines = [
            "gluetun|g:1|running|none|0",
            "vpn-routes|r:1|created|none|0",
            "job|j:1|exited|none|3",
        ];
        let (root, program) = fake("states", &lines).await;
        let runner = aegis_adapters::TokioRunner::default();
        let boxes = DockerContainers::with_runner(program.to_string_lossy(), &root, runner);
        let statuses = boxes.states(&project()).await.unwrap();
        let failed: Vec<String> = statuses
            .as_slice()
            .iter()
            .filter(|status| status.state().is_failed())
            .map(|status| status.service().to_string())
            .collect();
        assert_eq!(failed, ["vpn-routes", "job"]);
        assert_eq!(statuses.as_slice().len(), 3);
    });
}
