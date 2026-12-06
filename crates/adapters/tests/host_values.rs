//! The `${AEGIS_HOST_*}` variables of a mount source, resolved by the compose parser.

use aegis_adapters::{HostValues, compose};
use aegis_application::ParseError;
use aegis_domain::{Access, Mount};

fn first_mount(mount: &str) -> Result<Mount, ParseError> {
    first_mount_with(mount, &HostValues::stand_ins())
}

fn first_mount_with(mount: &str, values: &HostValues) -> Result<Mount, ParseError> {
    let text = format!("services:\n  app:\n    volumes:\n      - {mount}\n");
    let summary = compose::parse_with(&text, values)?;
    let service = summary.services().iter().next();
    let found = service.and_then(|service| service.mounts().iter().next().cloned());
    found.ok_or_else(|| ParseError::Invalid("no mount".to_owned()))
}

#[test]
fn a_mount_from_the_host_home_resolves_to_a_host_path() {
    let values = HostValues::stand_ins()
        .with("AEGIS_HOST_HOME", "/home/jao")
        .unwrap();
    let mount = first_mount_with("${AEGIS_HOST_HOME}/.local/share/docker:/data:ro", &values);
    let Ok(Mount::HostPath { source, access, .. }) = mount else {
        panic!("not a host path: {mount:?}");
    };
    assert_eq!(source.as_str(), "/home/jao/.local/share/docker");
    assert_eq!(access, Access::ReadOnly);
}

#[test]
fn a_long_bind_mount_of_the_docker_socket_resolves_to_a_host_path() {
    let text = "services:\n  a:\n    volumes:\n      - type: bind\n        source: ${AEGIS_HOST_DOCKER_SOCKET}\n        target: /var/run/docker.sock\n";
    let summary = compose::parse(text).unwrap();
    let mounts = summary.services().as_slice()[0]
        .mounts()
        .as_slice()
        .to_vec();
    assert!(
        matches!(&mounts[0], Mount::HostPath { source, .. } if source.as_str() == "/run/user/1000/docker.sock")
    );
}

#[test]
fn a_host_variable_the_host_does_not_provide_rejects_the_mount() {
    let mount = first_mount_with("${AEGIS_HOST_HOME}/x:/data", &HostValues::none());
    assert!(
        matches!(mount, Err(ParseError::Invalid(reason)) if reason.contains("AEGIS_HOST_HOME"))
    );
}

#[test]
fn a_variable_that_is_not_a_host_variable_still_rejects_the_mount() {
    assert!(first_mount("${DATA}/x:/data").is_err());
}
