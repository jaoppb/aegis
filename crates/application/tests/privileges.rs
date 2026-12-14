//! The devices and capabilities of a service: what a stack must declare and what a host allows.

use aegis_application::{
    DirEntry, EncryptionCheck, Outcome, RepoSource, SourceError, enforce_ceiling,
    validate_desired_state,
};
use aegis_domain::{
    Capabilities, Capability, Ceiling, ComposeSource, ComposeSummary, DesiredState, Device,
    Devices, Elevation, ExitNode, Grant, Host, HostName, Hosts, NodeLabel, Place, Problem,
    Rejection, Rejections, RepoPath, Service, ServiceGrant, ServiceGrants, ServiceName,
    ServiceSource, Services, Stack, StackDefinition, StackIdentity, StackKind, StackName,
    StackPolicy, StackState, Stacks, TailnetNode, TailnetNodes, TailnetTags, Volumes,
};

#[cfg(test)]
struct Nothing;

#[cfg(test)]
impl RepoSource for Nothing {
    fn contains(&self, _path: &RepoPath) -> Result<bool, SourceError> {
        Ok(false)
    }

    fn list_dir(&self, _path: &RepoPath) -> Result<Vec<DirEntry>, SourceError> {
        Ok(Vec::new())
    }

    fn read_file(&self, path: &RepoPath) -> Result<String, SourceError> {
        Err(SourceError::new(
            path.clone(),
            aegis_application::Reason::new(&"missing"),
        ))
    }
}

#[cfg(test)]
impl EncryptionCheck for Nothing {
    fn is_encrypted(&self, _file: &RepoPath, _text: &str) -> bool {
        true
    }
}

#[cfg(test)]
fn grant(devices: &[&str], capabilities: &[&str]) -> Grant {
    let devices = devices.iter().map(|text| Device::new(*text).unwrap());
    let capabilities = capabilities
        .iter()
        .map(|text| Capability::new(text).unwrap());
    Grant::new(
        devices.collect::<Devices>(),
        capabilities.collect::<Capabilities>(),
    )
}

#[cfg(test)]
fn name(text: &str) -> ServiceName {
    ServiceName::new(text).unwrap()
}

#[cfg(test)]
fn asking(service: &str, grant: Grant) -> Service {
    Service::new(name(service), ServiceSource::default()).with_requested(grant)
}

#[cfg(test)]
fn declaring(service: &str, grant: Grant) -> ServiceGrants {
    ServiceGrants::new(vec![ServiceGrant::new(
        name(service),
        grant,
        Place::default(),
    )])
}

#[cfg(test)]
fn outcome(kind: StackKind, policy: StackPolicy, services: Vec<Service>) -> Outcome {
    let compose = ComposeSummary::new(Services::new(services), Volumes::default());
    let definition = StackDefinition::new(policy, ComposeSource::new("a\nb\n"), compose);
    let identity = StackIdentity::new(StackName::new("stack").unwrap(), kind);
    let stack = Stack::new(identity, definition);
    let (hosts, reserved) = match kind {
        StackKind::Host => {
            let stacks = Stacks::new(vec![stack]);
            let host = Host::new(HostName::new("host").unwrap(), stacks);
            (vec![host], Stacks::default())
        }
        StackKind::Reserved => (Vec::new(), Stacks::new(vec![stack])),
    };
    let state = DesiredState::new(Hosts::new(hosts), reserved);
    Outcome::new(state, Rejections::default())
}

#[cfg(test)]
fn problems(outcome: &Outcome) -> Vec<Problem> {
    let found = outcome.rejected().iter().flat_map(Rejection::violations);
    found.map(|violation| violation.problem().clone()).collect()
}

#[cfg(test)]
fn validated(kind: StackKind, policy: StackPolicy, services: Vec<Service>) -> Vec<Problem> {
    let loaded = outcome(kind, policy, services);
    problems(&validate_desired_state(&loaded, &Nothing, &Nothing))
}

#[cfg(test)]
fn policy(privileges: ServiceGrants) -> StackPolicy {
    StackPolicy::default().with_privileges(privileges)
}

#[test]
fn a_service_that_asks_for_nothing_passes() {
    let found = validated(
        StackKind::Host,
        policy(ServiceGrants::default()),
        vec![asking("app", Grant::default())],
    );
    assert_eq!(found, []);
}

#[test]
fn an_undeclared_device_is_rejected_with_the_declaration_that_would_allow_it() {
    let asked = grant(&["/dev/dri:/dev/dri"], &[]);
    let found = validated(
        StackKind::Host,
        StackPolicy::default(),
        vec![asking("plex", asked.clone())],
    );
    assert_eq!(
        found,
        [Problem::UndeclaredGrant {
            service: name("plex"),
            missing: asked,
        }]
    );
    let message = found[0].to_string();
    assert!(
        message.contains("[privileges.plex] devices = [\"/dev/dri:/dev/dri\"]"),
        "{message}"
    );
}

#[test]
fn an_undeclared_capability_is_rejected() {
    let asked = grant(&[], &["SYS_NICE"]);
    let found = validated(
        StackKind::Host,
        StackPolicy::default(),
        vec![asking("app", asked)],
    );
    assert!(matches!(
        found.as_slice(),
        [Problem::UndeclaredGrant { .. }]
    ));
}

#[test]
fn a_declared_device_and_capability_pass() {
    let asked = grant(&["/dev/dri:/dev/dri"], &["SYS_NICE"]);
    let found = validated(
        StackKind::Host,
        policy(declaring("plex", asked.clone())),
        vec![asking("plex", asked)],
    );
    assert_eq!(found, []);
}

#[test]
fn a_declaration_for_another_service_does_not_allow_it() {
    let asked = grant(&["/dev/dri:/dev/dri"], &[]);
    let found = validated(
        StackKind::Host,
        policy(declaring("other", asked.clone())),
        vec![asking("plex", asked)],
    );
    assert!(matches!(
        found.as_slice(),
        [Problem::UndeclaredGrant { .. }]
    ));
}

#[test]
fn a_declaration_covers_only_what_it_lists() {
    let declared = grant(&["/dev/dri:/dev/dri"], &[]);
    let asked = grant(&["/dev/dri:/dev/dri", "/dev/kvm:/dev/kvm"], &[]);
    let found = validated(
        StackKind::Host,
        policy(declaring("plex", declared)),
        vec![asking("plex", asked)],
    );
    let [Problem::UndeclaredGrant { missing, .. }] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert_eq!(missing, &grant(&["/dev/kvm:/dev/kvm"], &[]));
}

#[test]
fn a_privileged_service_is_rejected_even_when_it_declares_everything() {
    let service = asking("app", Grant::default()).with_elevation(Elevation::Privileged);
    let found = validated(StackKind::Host, StackPolicy::default(), vec![service]);
    assert_eq!(
        found,
        [Problem::PrivilegedService {
            service: name("app")
        }]
    );
}

#[test]
fn the_tunnel_grant_needs_no_declaration_for_a_service_a_node_goes_via() {
    let tunnel = grant(&["/dev/net/tun:/dev/net/tun"], &["NET_ADMIN"]);
    let node = TailnetNode::new(NodeLabel::new("proxy").unwrap())
        .with_via(name("gluetun"))
        .with_exit_node(ExitNode::Offered);
    let nodes = TailnetNodes::new(vec![node]);
    let policy = StackPolicy::new(
        nodes,
        TailnetTags::parse_list("tag:app").unwrap(),
        StackState::Active,
    );
    let found = validated(StackKind::Host, policy, vec![asking("gluetun", tunnel)]);
    assert_eq!(found, []);
}

#[test]
fn the_tunnel_grant_is_not_free_for_a_service_that_is_not_a_via() {
    let tunnel = grant(&["/dev/net/tun:/dev/net/tun"], &["NET_ADMIN"]);
    let found = validated(
        StackKind::Host,
        StackPolicy::default(),
        vec![asking("vpn", tunnel)],
    );
    assert!(matches!(
        found.as_slice(),
        [Problem::UndeclaredGrant { .. }]
    ));
}

#[test]
fn the_tunnel_grant_is_free_in_a_reserved_stack() {
    let tunnel = grant(&["/dev/net/tun:/dev/net/tun"], &["NET_ADMIN"]);
    let found = validated(
        StackKind::Reserved,
        StackPolicy::default(),
        vec![asking("tailscale", tunnel)],
    );
    assert_eq!(found, []);
}

#[cfg(test)]
fn host_stack_names(outcome: &Outcome) -> usize {
    outcome
        .state()
        .hosts()
        .iter()
        .map(|host| host.stacks().len())
        .sum()
}

#[test]
fn a_declaration_over_the_ceiling_rejects_the_stack_and_names_the_variable() {
    let asked = grant(&["/dev/dri:/dev/dri"], &["SYS_NICE"]);
    let loaded = outcome(
        StackKind::Host,
        policy(declaring("plex", asked.clone())),
        vec![asking("plex", asked)],
    );
    let validated = validate_desired_state(&loaded, &Nothing, &Nothing);
    assert_eq!(problems(&validated), []);
    let capped = enforce_ceiling(
        &validated,
        &Ceiling::new(grant(&["/dev/dri:/dev/dri"], &[])),
    );
    assert_eq!(host_stack_names(&capped), 0);
    let found = problems(&capped);
    assert_eq!(
        found,
        [Problem::GrantOverCeiling {
            service: name("plex"),
            excess: grant(&[], &["SYS_NICE"]),
        }]
    );
    assert!(found[0].to_string().contains("AEGIS_ALLOW_CAPS"));
}

#[test]
fn a_declaration_within_the_ceiling_keeps_the_stack() {
    let asked = grant(&["/dev/dri:/dev/dri"], &["SYS_NICE"]);
    let loaded = outcome(
        StackKind::Host,
        policy(declaring("plex", asked.clone())),
        vec![asking("plex", asked.clone())],
    );
    let validated = validate_desired_state(&loaded, &Nothing, &Nothing);
    let capped = enforce_ceiling(&validated, &Ceiling::new(asked));
    assert_eq!(host_stack_names(&capped), 1);
    assert_eq!(problems(&capped), []);
}

#[test]
fn an_empty_ceiling_allows_no_declaration() {
    let asked = grant(&[], &["SYS_NICE"]);
    let loaded = outcome(
        StackKind::Host,
        policy(declaring("app", asked.clone())),
        vec![asking("app", asked)],
    );
    let validated = validate_desired_state(&loaded, &Nothing, &Nothing);
    let capped = enforce_ceiling(&validated, &Ceiling::default());
    assert_eq!(host_stack_names(&capped), 0);
}

#[test]
fn a_stack_rejected_for_an_undeclared_key_is_not_reported_for_the_ceiling_too() {
    let asked = grant(&[], &["SYS_NICE"]);
    let loaded = outcome(
        StackKind::Host,
        StackPolicy::default(),
        vec![asking("app", asked)],
    );
    let validated = validate_desired_state(&loaded, &Nothing, &Nothing);
    let capped = enforce_ceiling(&validated, &Ceiling::default());
    assert!(matches!(
        problems(&capped).as_slice(),
        [Problem::UndeclaredGrant { .. }]
    ));
}
