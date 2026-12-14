//! The rejoin adapter against a fake `docker` executable that lists and inspects fixed containers.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use aegis_adapters::DockerRejoin;
use aegis_application::Rejoin;
use aegis_domain::{NodeLabel, ProjectName, ServiceName, StackName, TailnetNode};

const SIDECAR: &str = "aaaa";
const OLD: &str = "2026-11-29T21:00:00.5Z";
const NEW: &str = "2026-11-29T21:05:00.25Z";

/// A fake `docker` that answers `ps` with the ids and `inspect` with `lines`, and logs every call.
#[cfg(test)]
async fn fake(name: &str, lines: &[String]) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("aegis-rejoin-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&root).await.ok();
    tokio::fs::create_dir_all(&root).await.unwrap();
    let log = root.join("log");
    let inspected = root.join("inspect");
    tokio::fs::write(&inspected, lines.join("\n"))
        .await
        .unwrap();
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> {log}\ncase \"$1\" in\n  ps) echo aaaa; echo bbbb ;;\n  inspect) cat {inspected} ;;\nesac\n",
        log = log.display(),
        inspected = inspected.display()
    );
    let program = root.join("docker");
    tokio::fs::write(&program, script).await.unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    tokio::fs::set_permissions(&program, executable)
        .await
        .unwrap();
    (program, log)
}

#[cfg(test)]
fn line(fields: [&str; 4]) -> String {
    let [identifier, service, network, started] = fields;
    format!("{identifier}|{service}|{network}|{started}")
}

#[cfg(test)]
fn sidecar(started: &str) -> String {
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

#[cfg(test)]
async fn rejoin(name: &str, lines: &[String]) -> String {
    let (program, log) = fake(name, lines).await;
    let docker = DockerRejoin::with_program(program.display().to_string());
    docker.rejoin(&project(), &node()).await.unwrap();
    tokio::fs::read_to_string(log).await.unwrap()
}

#[test]
fn a_service_started_before_its_sidecar_restarted_is_restarted() {
    runtime().block_on(async {
        let joined = line(["bbbb", "nfs", "container:aaaa", OLD]);
        let ran = rejoin("stale", &[sidecar(NEW), joined]).await;
        assert!(ran.contains("restart bbbb"), "{ran}");
        assert!(
            ran.contains("label=com.docker.compose.project=aegis-sharefile"),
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
        assert!(ran.contains("restart bbbb"), "{ran}");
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
fn every_stale_service_is_restarted_in_one_call() {
    runtime().block_on(async {
        let first = line(["bbbb", "nfs", "container:aaaa", OLD]);
        let second = line(["cccc", "timemachine", "container:aaaa", OLD]);
        let ran = rejoin("several", &[sidecar(NEW), first, second]).await;
        assert!(ran.contains("restart bbbb cccc"), "{ran}");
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
fn a_malformed_line_is_skipped() {
    runtime().block_on(async {
        let joined = line(["bbbb", "nfs", "container:aaaa", OLD]);
        let ran = rejoin("malformed", &[sidecar(NEW), "garbage".to_owned(), joined]).await;
        assert!(ran.contains("restart bbbb"), "{ran}");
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
        let (program, log) = fake("vpn", &[vpn, joined]).await;
        let docker = DockerRejoin::with_program(program.display().to_string());
        docker.rejoin(&project(), &node_via_vpn()).await.unwrap();
        let ran = tokio::fs::read_to_string(log).await.unwrap();
        assert!(ran.contains("restart bbbb"), "{ran}");
    });
}

#[test]
fn a_docker_failure_is_an_error() {
    runtime().block_on(async {
        let docker = DockerRejoin::with_program("/nonexistent/docker");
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
