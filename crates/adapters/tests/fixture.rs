//! Loads the fixture repositories from disk through the real adapters.

use std::path::PathBuf;

use aegis_adapters::{FsRepo, SerdeStackParser};
use aegis_application::{Outcome, load_desired_state};
use aegis_domain::{
    Access, EnvFile, ImageRef, Mount, Presence, Problem, Rejection, Service, Stack, StackKind,
    StackState, UpdatePolicy, Violation,
};

fn load(name: &str) -> Outcome {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name);
    load_desired_state(&FsRepo::new(root), &SerdeStackParser::offline())
}

fn stack(name: &str) -> Option<Stack> {
    let host = load("jao-server").state().hosts().iter().next()?.clone();
    host.stacks()
        .iter()
        .find(|stack| stack.name().as_str() == name)
        .cloned()
}

/// The named service of the named stack.
fn service(stack_name: &str, service_name: &str) -> Option<Service> {
    let stack = stack(stack_name)?;
    let mut services = stack.compose().services().iter();
    services
        .find(|service| service.name().as_str() == service_name)
        .cloned()
}

#[test]
fn the_jao_server_stacks_load_into_typed_state() {
    let outcome = load("jao-server");
    let state = outcome.state();
    let host = &state.hosts().as_slice()[0];
    let names: Vec<&str> = host
        .stacks()
        .iter()
        .map(|stack| stack.name().as_str())
        .collect();
    let expected = [
        "ai-memory",
        "clip-cascade",
        "ferrous",
        "monitoring",
        "pihole",
        "proxy",
        "sharefile",
        "vaultwarden",
    ];
    assert_eq!(host.name().as_str(), "jao-server");
    assert_eq!(names, expected);
}

#[test]
fn a_named_volume_and_an_env_file_are_summarised() {
    let stack = stack("vaultwarden").unwrap();
    let service = &stack.compose().services().as_slice()[0];
    assert_eq!(
        service.source().image().map(ImageRef::as_str),
        Some("vaultwarden/server:1.34.3")
    );
    assert_eq!(service.env_files().as_slice()[0].path().as_str(), ".env");
    assert!(
        matches!(&service.mounts().as_slice()[0], Mount::Named { volume, .. } if volume.as_str() == "vaultwarden-data")
    );
    assert_eq!(
        stack.compose().volumes().as_slice()[0].as_str(),
        "vaultwarden-data"
    );
}

#[test]
fn a_relative_mount_is_read_only() {
    let prometheus = service("monitoring", "prometheus").unwrap();
    assert!(matches!(
        &prometheus.mounts().as_slice()[0],
        Mount::Relative {
            access: Access::ReadOnly,
            ..
        }
    ));
}

#[test]
fn a_host_path_mount_is_absolute() {
    let sharefile = service("sharefile", "sharefile").unwrap();
    assert!(matches!(
        &sharefile.mounts().as_slice()[0],
        Mount::HostPath {
            access: Access::ReadWrite,
            ..
        }
    ));
}

#[test]
fn a_long_form_build_is_summarised() {
    let build = service("ferrous", "ferrous")
        .unwrap()
        .source()
        .build()
        .cloned()
        .unwrap();
    assert_eq!(build.context().as_str(), ".");
    assert_eq!(build.dockerfile().unwrap().as_str(), "Dockerfile");
}

#[test]
fn a_short_form_build_is_the_context() {
    let build = service("sharefile", "sharefile")
        .unwrap()
        .source()
        .build()
        .cloned()
        .unwrap();
    assert_eq!(build.context().as_str(), "./app");
    assert_eq!(build.dockerfile(), None);
}

#[test]
fn the_long_mount_form_is_understood() {
    let caddy = service("proxy", "caddy").unwrap();
    assert!(
        matches!(&caddy.mounts().as_slice()[1], Mount::Named { volume, .. } if volume.as_str() == "caddy-data")
    );
    assert!(matches!(
        &caddy.mounts().as_slice()[2],
        Mount::HostPath {
            access: Access::ReadOnly,
            ..
        }
    ));
}

#[test]
fn env_file_lists_and_mappings_are_understood() {
    let grafana = service("monitoring", "grafana").unwrap();
    let paths: Vec<&str> = grafana
        .env_files()
        .iter()
        .map(|file| file.path().as_str())
        .collect();
    assert_eq!(paths, [".env", "./grafana.env"]);
    let optional: Vec<Presence> = grafana.env_files().iter().map(EnvFile::presence).collect();
    assert_eq!(optional, [Presence::Required, Presence::Optional]);
}

#[test]
fn nodes_and_tags_come_from_the_policy_file() {
    let policy = stack("vaultwarden").unwrap().policy().clone();
    let node = &policy.nodes().as_slice()[0];
    let route = &node.routes().as_slice()[0];
    assert_eq!(node.hostname().as_str(), "vaultwarden");
    assert_eq!(
        (route.service().as_str(), route.port().get()),
        ("vaultwarden", 80)
    );
    assert_eq!(policy.tags().as_slice()[0].as_str(), "tag:aegis-service");
}

#[test]
fn monitoring_serves_grafana_and_prometheus_on_one_hostname() {
    let policy = stack("monitoring").unwrap().policy().clone();
    assert_eq!(policy.nodes().len(), 1);
    let node = &policy.nodes().as_slice()[0];
    let paths: Vec<&str> = node
        .routes()
        .iter()
        .map(|route| route.path().as_str())
        .collect();
    assert_eq!(node.hostname().as_str(), "monitoring");
    assert_eq!(paths, ["/grafana", "/prometheus"]);
}

#[test]
fn a_stack_without_a_policy_file_has_the_defaults() {
    let policy = stack("ferrous").unwrap().policy().clone();
    assert!(policy.nodes().is_empty());
    assert_eq!(policy.update(), &UpdatePolicy::default());
    assert_eq!(policy.state(), StackState::Active);
}

#[test]
fn aegis_own_stacks_are_reserved() {
    let reserved = load("jao-server").state().reserved().clone();
    assert_eq!(reserved.as_slice()[0].name().as_str(), "controller");
    assert_eq!(reserved.as_slice()[0].kind(), StackKind::Reserved);
}

#[test]
fn every_problem_in_a_broken_repository_is_reported() {
    let outcome = load("invalid");
    let found: Vec<&Problem> = outcome
        .rejected()
        .iter()
        .flat_map(Rejection::violations)
        .map(Violation::problem)
        .collect();
    let unknown = found.iter().any(|problem| {
        matches!(problem, Problem::InvalidPolicy { reason } if reason.contains("unknown field `colour`"))
    });
    assert_eq!(found.len(), 3);
    assert!(unknown);
    assert!(found.contains(&&Problem::MissingCompose));
    assert!(
        found
            .iter()
            .any(|problem| matches!(problem, Problem::InvalidCompose { .. }))
    );
}

#[test]
fn a_missing_repository_loads_as_empty() {
    assert_eq!(load("does-not-exist"), Outcome::default());
}
