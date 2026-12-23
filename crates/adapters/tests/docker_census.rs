//! The census against a fake Engine API: it asks the daemon and starts no program.

use std::process::Command;

use aegis_adapters::DockerCensus;
use aegis_application::{Census, Inventory};
use aegis_domain::{ProjectName, StackName};

pub mod fake_engine;
pub mod temp_root;
use fake_engine::{FakeEngine, containers_reply};

/// Set in the child process, whose `PATH` is empty.
const INNER: &str = "AEGIS_CENSUS_WITHOUT_PATH";

#[test]
fn a_moved_adapter_works_with_an_empty_path() {
    if std::env::var_os(INNER).is_some() {
        return census_of_an_empty_daemon();
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_moved_adapter_works_with_an_empty_path"])
        .env(INNER, "1")
        .env("PATH", "")
        .status()
        .unwrap();
    assert!(status.success());
}

#[cfg(test)]
fn census_of_an_empty_daemon() {
    let daemon = FakeEngine::start("census", |call| containers_reply(call, &[]).unwrap());
    let project = ProjectName::for_stack(&StackName::new("web").unwrap()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let census = DockerCensus::with_socket(daemon.socket());
    let found = runtime.block_on(census.census(&project)).unwrap();
    assert_eq!(found, Census::default());
    assert_eq!(daemon.received().len(), 1);
}
