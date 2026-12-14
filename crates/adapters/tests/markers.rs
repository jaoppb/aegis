//! The marker files of rolled-back commits: where they live and how an older agent's file moves.

use std::future::Future;
use std::path::PathBuf;

use aegis_adapters::{Cause, Kind, Marker, Markers};
use aegis_domain::{CommitSha, ProjectName, StackName};

#[cfg(test)]
fn project(stack: &str) -> ProjectName {
    ProjectName::for_stack(&StackName::new(stack).unwrap()).unwrap()
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn markers(name: &str) -> Markers {
    let root: PathBuf =
        std::env::temp_dir().join(format!("aegis-markers-{}-{name}", std::process::id()));
    block_on(tokio::fs::remove_dir_all(&root)).ok();
    block_on(tokio::fs::create_dir_all(root.join("repo/.git"))).unwrap();
    Markers::new(root.join("state"), root.join("repo"))
}

#[cfg(test)]
fn marker(stack: &str, kind: Kind) -> Marker {
    let commit = CommitSha::new("abcdef1").unwrap();
    Marker::new(project(stack), commit, kind).because(Cause::DeployFailed)
}

#[test]
fn a_marker_is_one_file_per_project_in_the_state_directory() {
    let markers = markers("path");
    block_on(markers.write(&marker("controller", Kind::Rollback)));
    let path = markers.state().join("aegis-controller.toml");
    assert_eq!(markers.path(&project("controller")), path);
    assert!(path.exists());
    assert!(
        !markers
            .checkout()
            .join(".git/aegis-rollback-failed-aegis-controller")
            .exists()
    );
}

#[test]
fn a_marker_reads_back_what_was_written() {
    let markers = markers("roundtrip");
    let written = marker("agent", Kind::Handoff);
    block_on(markers.write(&written));
    let read = block_on(markers.read(&project("agent"), Kind::Handoff));
    assert_eq!(read, Some(written));
}

#[test]
fn the_rollback_pins_of_a_project_sit_beside_its_marker() {
    let markers = markers("pins");
    let pins = markers.pins_path(&project("controller"));
    assert_eq!(pins, markers.state().join("aegis-controller.pins.yaml"));
}

#[test]
fn a_loose_rollback_file_of_an_older_agent_is_still_honoured() {
    let markers = markers("legacy-rollback");
    let legacy = markers
        .checkout()
        .join(".git/aegis-rollback-failed-aegis-controller");
    block_on(tokio::fs::write(legacy, "abcdef1\nsome old text\n")).unwrap();
    let read = block_on(markers.read(&project("controller"), Kind::Rollback)).unwrap();
    assert_eq!(read.commit().as_str(), "abcdef1");
    assert_eq!(read.cause(), Cause::Unspecified);
}

#[test]
fn the_loose_handoff_file_belongs_to_the_agents_own_project() {
    let markers = markers("legacy-handoff");
    let legacy = markers.checkout().join(".git/aegis-handoff-failed");
    block_on(tokio::fs::write(legacy, "abcdef1\nreason\n")).unwrap();
    let read = block_on(markers.read(&project("agent"), Kind::Handoff));
    assert_eq!(read.unwrap().kind(), Kind::Handoff);
    assert!(block_on(markers.read(&project("agent"), Kind::Rollback)).is_none());
}

#[test]
fn writing_a_marker_deletes_the_loose_file_it_replaces() {
    let markers = markers("migrate");
    let legacy = markers
        .checkout()
        .join(".git/aegis-rollback-failed-aegis-controller");
    block_on(tokio::fs::write(&legacy, "abcdef1\nold\n")).unwrap();
    block_on(markers.write(&marker("controller", Kind::Rollback)));
    assert!(!legacy.exists());
    let read = block_on(markers.read(&project("controller"), Kind::Rollback)).unwrap();
    assert_eq!(read.cause(), Cause::DeployFailed);
}

#[test]
fn the_state_file_wins_over_a_loose_one() {
    let markers = markers("precedence");
    block_on(markers.write(&marker("controller", Kind::Rollback)));
    let legacy = markers
        .checkout()
        .join(".git/aegis-rollback-failed-aegis-controller");
    block_on(tokio::fs::write(legacy, "0123456\nold\n")).unwrap();
    let read = block_on(markers.read(&project("controller"), Kind::Rollback)).unwrap();
    assert_eq!(read.commit().as_str(), "abcdef1");
}

#[test]
fn clearing_forgets_the_marker_and_the_loose_file() {
    let markers = markers("clear");
    block_on(markers.write(&marker("controller", Kind::Rollback)));
    let legacy = markers
        .checkout()
        .join(".git/aegis-rollback-failed-aegis-controller");
    block_on(tokio::fs::write(&legacy, "abcdef1\nold\n")).unwrap();
    block_on(markers.clear(&project("controller"), Kind::Rollback));
    assert!(block_on(markers.read(&project("controller"), Kind::Rollback)).is_none());
    assert!(!legacy.exists());
}

#[test]
fn listing_names_every_marker_of_the_state_directory_by_project() {
    let markers = markers("list");
    block_on(markers.write(&marker("web", Kind::Rollback)));
    block_on(markers.write(&marker("agent", Kind::Handoff)));
    block_on(tokio::fs::write(markers.state().join("notes.txt"), "x")).unwrap();
    let listed = block_on(markers.list());
    let names: Vec<String> = listed
        .iter()
        .map(|each| each.project().to_string())
        .collect();
    assert_eq!(names, ["aegis-agent", "aegis-web"]);
}

#[test]
fn a_state_directory_that_does_not_exist_lists_nothing() {
    let listed = block_on(markers("empty").list());
    assert_eq!(listed.len(), 0);
}

#[test]
fn a_marker_file_that_is_not_valid_is_ignored() {
    let markers = markers("invalid");
    block_on(tokio::fs::create_dir_all(markers.state())).unwrap();
    block_on(tokio::fs::write(
        markers.path(&project("web")),
        "rolled_back = 1",
    ))
    .unwrap();
    assert!(block_on(markers.read(&project("web"), Kind::Rollback)).is_none());
}
