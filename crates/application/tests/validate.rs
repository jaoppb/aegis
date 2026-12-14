//! Behaviour of the validation rules through their ports, with in-memory fakes.

use std::collections::BTreeMap;

use aegis_application::{
    DirEntry, EncryptionCheck, EntryKind, EntryName, Outcome, Reason, RepoSource, SourceError,
    validate_desired_state,
};
use aegis_domain::{
    Access, Build, Cidr, Cidrs, ComposeSource, ComposeSummary, ContainerPath, DeclaredPath,
    DesiredState, EnvFile, EnvFiles, ExitNode, Host, HostName, HostPath, Hosts, ImagePins,
    ImageRef, Line, Mount, Mounts, NodeLabel, Place, Port, Presence, Problem, Rejection,
    Rejections, RepoPath, Route, RoutePath, Service, ServiceName, ServiceNames, ServiceSource,
    Services, Stack, StackDefinition, StackIdentity, StackKind, StackName, StackPolicy, StackState,
    Stacks, TailnetNode, TailnetNodes, TailnetTags, TunnelMode, Violations, VolumeName, Volumes,
};

/// A repository of files; a file is "encrypted" when its text starts with `ENC`.
#[cfg(test)]
struct Memory(BTreeMap<String, String>);

#[cfg(test)]
impl Memory {
    fn with(files: &[(&str, &str)]) -> Self {
        let files = files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()));
        Self(files.collect())
    }
}

#[cfg(test)]
impl RepoSource for Memory {
    fn contains(&self, path: &RepoPath) -> Result<bool, SourceError> {
        Ok(self.0.contains_key(path.as_str()))
    }

    fn list_dir(&self, _path: &RepoPath) -> Result<Vec<DirEntry>, SourceError> {
        Ok(vec![DirEntry::new(EntryName::new("x"), EntryKind::Other)])
    }

    fn read_file(&self, path: &RepoPath) -> Result<String, SourceError> {
        let missing = || SourceError::new(path.clone(), Reason::new(&"missing"));
        self.0.get(path.as_str()).cloned().ok_or_else(missing)
    }
}

#[cfg(test)]
struct Prefix;

#[cfg(test)]
impl EncryptionCheck for Prefix {
    fn is_encrypted(&self, _file: &RepoPath, text: &str) -> bool {
        text.starts_with("ENC")
    }
}

#[cfg(test)]
fn service(mounts: Vec<Option<Mount>>, env_files: Vec<Option<EnvFile>>) -> Option<Service> {
    let name = ServiceName::new("app").ok()?;
    let mounts: Option<Vec<Mount>> = mounts.into_iter().collect();
    let env_files: Option<Vec<EnvFile>> = env_files.into_iter().collect();
    Some(
        Service::new(name, ServiceSource::default())
            .with_mounts(Mounts::new(mounts?))
            .with_env_files(EnvFiles::new(env_files?)),
    )
}

#[cfg(test)]
fn outcome_of(service: Service) -> Option<Outcome> {
    outcome_with(service, Volumes::default())
}

#[cfg(test)]
fn outcome_with(service: Service, volumes: Volumes) -> Option<Outcome> {
    let services = Services::new(vec![service]);
    let compose = ComposeSummary::new(services, volumes);
    let source = ComposeSource::new("a\nb\n");
    let definition = StackDefinition::new(StackPolicy::default(), source, compose);
    let identity = StackIdentity::new(StackName::new("stack").ok()?, StackKind::Host);
    let stack = Stack::new(identity, definition);
    let host = Host::new(HostName::new("host").ok()?, Stacks::new(vec![stack]));
    let state = DesiredState::new(Hosts::new(vec![host]), Stacks::default());
    Some(Outcome::new(state, Rejections::default()))
}

#[cfg(test)]
fn relative(path: &str, access: Access) -> Option<Mount> {
    Some(Mount::Relative {
        source: RepoPath::new(path).ok()?,
        target: ContainerPath::new("/x").ok()?,
        access,
    })
}

#[cfg(test)]
fn env(path: &str, presence: Presence) -> Option<EnvFile> {
    Some(EnvFile::new(RepoPath::new(path).ok()?, presence))
}

#[cfg(test)]
fn validated(
    files: &[(&str, &str)],
    mounts: Vec<Option<Mount>>,
    env_files: Vec<Option<EnvFile>>,
) -> Option<Outcome> {
    let outcome = outcome_of(service(mounts, env_files)?)?;
    Some(validate_desired_state(
        &outcome,
        &Memory::with(files),
        &Prefix,
    ))
}

#[cfg(test)]
fn problems(
    files: &[(&str, &str)],
    mounts: Vec<Option<Mount>>,
    env_files: Vec<Option<EnvFile>>,
) -> Option<Vec<Problem>> {
    let outcome = validated(files, mounts, env_files)?;
    let found = outcome.rejected().iter().flat_map(Rejection::violations);
    Some(found.map(|violation| violation.problem().clone()).collect())
}

#[test]
fn a_read_only_mount_of_an_existing_file_passes() {
    let files = [("hosts/host/stack/conf.toml", "x")];
    let mounts = vec![relative("./conf.toml", Access::ReadOnly)];
    assert_eq!(problems(&files, mounts, vec![]).unwrap(), []);
}

#[test]
fn a_writable_relative_mount_is_a_violation() {
    let files = [("hosts/host/stack/data", "x")];
    let mounts = vec![relative("./data", Access::ReadWrite)];
    let found = problems(&files, mounts, vec![]).unwrap();
    assert!(matches!(
        found.as_slice(),
        [Problem::WritableRelativeMount { .. }]
    ));
}

#[test]
fn a_missing_and_writable_mount_reports_both() {
    let mounts = vec![relative("./data", Access::ReadWrite)];
    assert_eq!(problems(&[], mounts, vec![]).unwrap().len(), 2);
}

#[test]
fn a_plaintext_env_file_is_a_violation_and_an_encrypted_one_is_not() {
    let plain = [("hosts/host/stack/.env", "A=b")];
    let sealed = [("hosts/host/stack/.env", "ENC[a]")];
    let found = problems(&plain, vec![], vec![env(".env", Presence::Required)]).unwrap();
    assert!(matches!(found.as_slice(), [Problem::NotEncrypted { .. }]));
    let files = vec![env(".env", Presence::Required)];
    assert_eq!(problems(&sealed, vec![], files).unwrap(), []);
}

#[test]
fn an_optional_env_file_may_be_absent_but_a_required_one_may_not() {
    let optional = vec![env(".env", Presence::Optional)];
    let required = vec![env(".env", Presence::Required)];
    assert_eq!(problems(&[], vec![], optional).unwrap(), []);
    assert!(matches!(
        problems(&[], vec![], required).unwrap().as_slice(),
        [Problem::MissingFile { .. }]
    ));
}

#[test]
fn a_violation_points_at_the_compose_line() {
    let outcome = validated(&[], vec![], vec![env("b", Presence::Required)]).unwrap();
    let violation = &outcome.rejected().as_slice()[0].violations().as_slice()[0];
    assert_eq!(
        violation.to_string().split(": ").next(),
        Some("hosts/host/stack/compose.yaml:2")
    );
}

#[test]
fn a_rejected_stack_leaves_the_state() {
    let outcome = validated(&[], vec![], vec![env("b", Presence::Required)]).unwrap();
    assert!(outcome.state().hosts().as_slice()[0].stacks().is_empty());
    assert_eq!(outcome.rejected().len(), 1);
}

#[test]
fn validation_keeps_the_fleet_pins_and_the_fleet_file() {
    let outcome = outcome_of(service(vec![], vec![]).unwrap()).unwrap();
    let pins = ImagePins::pinning(None, Some(ImageRef::new("caddy:2.11.0").unwrap()));
    let state = outcome.state().clone().with_fleet_images(pins.clone());
    let state = state.with_fleet_source(ComposeSource::new("[images]\n"));
    let outcome = Outcome::new(state, Rejections::default());
    let kept = validate_desired_state(&outcome, &Memory::with(&[]), &Prefix);
    assert_eq!(kept.state().fleet_images(), &pins);
    assert!(kept.state().fleet_source().is_some());
}

#[cfg(test)]
fn built(context: &str, dockerfile: Option<&str>) -> Option<Service> {
    let build = Build::new(
        DeclaredPath::new(context).ok()?,
        dockerfile.and_then(|file| DeclaredPath::new(file).ok()),
    );
    let name = ServiceName::new("app").ok()?;
    Some(Service::new(name, ServiceSource::new(None, Some(build))))
}

#[cfg(test)]
fn build_problems(files: &[(&str, &str)], service: Option<Service>) -> Option<Vec<Problem>> {
    let outcome = validate_desired_state(&outcome_of(service?)?, &Memory::with(files), &Prefix);
    let found = outcome.rejected().iter().flat_map(Rejection::violations);
    Some(found.map(|violation| violation.problem().clone()).collect())
}

#[test]
fn a_build_context_that_escapes_the_stack_is_a_violation() {
    for context in ["../shared", "/opt/src"] {
        let found = build_problems(&[], built(context, None)).unwrap();
        assert!(matches!(
            found.as_slice(),
            [Problem::BuildOutsideStack { .. }]
        ));
    }
}

#[test]
fn a_missing_build_context_is_a_violation() {
    let found = build_problems(&[], built("./app", None)).unwrap();
    assert!(matches!(
        found.as_slice(),
        [Problem::MissingBuildContext { .. }]
    ));
}

#[test]
fn a_dockerfile_that_leaves_the_stack_is_a_violation() {
    let files = [("hosts/host/stack/app", "x")];
    let found = build_problems(&files, built("./app", Some("../../Dockerfile"))).unwrap();
    assert!(matches!(
        found.as_slice(),
        [Problem::BuildOutsideStack { .. }]
    ));
    let inside = build_problems(&files, built("./app", Some("../Dockerfile"))).unwrap();
    assert_eq!(inside, []);
}

#[cfg(test)]
fn named_mount(volume: &str) -> Option<Mount> {
    Some(Mount::Named {
        volume: VolumeName::new(volume).ok()?,
        target: ContainerPath::new("/x").ok()?,
        access: Access::ReadWrite,
    })
}

#[cfg(test)]
fn mount_service(mounts: Vec<Option<Mount>>) -> Option<Service> {
    service(mounts, vec![])
}

#[cfg(test)]
fn volume_problems(declared: &[&str]) -> Option<Vec<Problem>> {
    let volumes: Option<Vec<VolumeName>> = declared
        .iter()
        .map(|name| VolumeName::new(*name).ok())
        .collect();
    let service = mount_service(vec![named_mount("data")])?;
    let outcome = outcome_with(service, Volumes::new(volumes?))?;
    let outcome = validate_desired_state(&outcome, &Memory::with(&[]), &Prefix);
    let found = outcome.rejected().iter().flat_map(Rejection::violations);
    Some(found.map(|violation| violation.problem().clone()).collect())
}

#[test]
fn a_named_volume_must_be_declared() {
    let found = volume_problems(&[]).unwrap();
    assert!(matches!(
        found.as_slice(),
        [Problem::UndeclaredVolume { .. }]
    ));
    assert_eq!(volume_problems(&["data"]).unwrap(), []);
}

#[test]
fn host_path_anonymous_and_tmpfs_mounts_are_allowed() {
    let mounts = vec![
        Some(Mount::HostPath {
            source: HostPath::new("/srv/data").unwrap(),
            target: ContainerPath::new("/x").unwrap(),
            access: Access::ReadWrite,
        }),
        Some(Mount::Anonymous {
            target: ContainerPath::new("/a").unwrap(),
        }),
        Some(Mount::Tmpfs {
            target: ContainerPath::new("/t").unwrap(),
        }),
    ];
    assert_eq!(problems(&[], mounts, vec![]).unwrap(), []);
}

#[test]
fn earlier_rejections_survive_and_the_valid_stack_is_kept() {
    let earlier = Rejection::new(
        RepoPath::new("hosts/host/broken").unwrap(),
        Violations::default(),
    );
    let outcome = outcome_of(service(vec![], vec![]).unwrap()).unwrap();
    let outcome = Outcome::new(
        outcome.state().clone(),
        Rejections::new(vec![earlier.clone()]),
    );
    let validated = validate_desired_state(&outcome, &Memory::with(&[]), &Prefix);
    assert_eq!(validated.rejected().as_slice(), [earlier]);
    assert_eq!(validated.state().hosts().as_slice()[0].stacks().len(), 1);
}

#[test]
fn a_failing_repository_read_is_a_violation() {
    let outcome = outcome_of(service(vec![relative("./x", Access::ReadOnly)], vec![]).unwrap());
    let validated = validate_desired_state(&outcome.unwrap(), &Broken, &Prefix);
    let found = validated.rejected().iter().flat_map(Rejection::violations);
    assert!(
        found
            .into_iter()
            .any(|violation| matches!(violation.problem(), Problem::Unreadable { .. }))
    );
}

#[cfg(test)]
struct Broken;

#[cfg(test)]
impl RepoSource for Broken {
    fn contains(&self, path: &RepoPath) -> Result<bool, SourceError> {
        Err(SourceError::new(path.clone(), Reason::new(&"boom")))
    }

    fn list_dir(&self, path: &RepoPath) -> Result<Vec<DirEntry>, SourceError> {
        Err(SourceError::new(path.clone(), Reason::new(&"boom")))
    }

    fn read_file(&self, path: &RepoPath) -> Result<String, SourceError> {
        Err(SourceError::new(path.clone(), Reason::new(&"boom")))
    }
}

#[test]
fn an_escaping_context_and_dockerfile_report_one_violation() {
    let found = build_problems(&[], built("../../ctx", Some("../../Dockerfile"))).unwrap();
    assert!(matches!(
        found.as_slice(),
        [Problem::BuildOutsideStack { .. }]
    ));
}

#[cfg(test)]
fn app_tags() -> TailnetTags {
    TailnetTags::parse_list("tag:app").unwrap()
}

#[cfg(test)]
fn label(text: &str) -> NodeLabel {
    NodeLabel::new(text).unwrap()
}

#[cfg(test)]
fn name(text: &str) -> ServiceName {
    ServiceName::new(text).unwrap()
}

/// A node named `hostname` that serves each `(path, service)` over HTTPS.
#[cfg(test)]
fn routed(hostname: &str, routes: &[(&str, &str)]) -> TailnetNode {
    let routes = routes.iter().map(|(path, service)| {
        Route::new(
            RoutePath::new(*path).unwrap(),
            name(service),
            Port::new(80).unwrap(),
        )
    });
    TailnetNode::new(label(hostname)).with_routes(routes.collect())
}

/// A node named `hostname` that `services` join.
#[cfg(test)]
fn joined(hostname: &str, services: &[&str]) -> TailnetNode {
    let services = services.iter().map(|service| name(service));
    TailnetNode::new(label(hostname)).with_join(services.collect())
}

#[test]
fn a_node_and_a_route_equal_the_same_value_written_elsewhere() {
    let line = Place::new(Line::new(7));
    let route = Route::new(
        RoutePath::new("/").unwrap(),
        name("web"),
        Port::new(80).unwrap(),
    );
    assert_eq!(route.clone().in_place(line), route);
    let node = TailnetNode::new(label("web"));
    assert_eq!(node.clone().in_place(line), node);
}

#[cfg(test)]
fn plain(service_names: &[&str]) -> Vec<Service> {
    let names = service_names.iter();
    names
        .map(|text| service_with(text, aegis_domain::Networking::Default))
        .collect()
}

#[cfg(test)]
fn problems_of(policy: StackPolicy, services: Vec<Service>, volumes: &[&str]) -> Vec<Problem> {
    let declared = volumes.iter().map(|text| VolumeName::new(*text).unwrap());
    let compose = ComposeSummary::new(Services::new(services), Volumes::new(declared.collect()));
    let definition = StackDefinition::new(policy, ComposeSource::new("a\nb\n"), compose);
    let identity = StackIdentity::new(StackName::new("stack").unwrap(), StackKind::Host);
    let host = Host::new(
        HostName::new("host").unwrap(),
        Stacks::new(vec![Stack::new(identity, definition)]),
    );
    let state = DesiredState::new(Hosts::new(vec![host]), Stacks::default());
    let outcome = Outcome::new(state, Rejections::default());
    let validated = validate_desired_state(&outcome, &Memory::with(&[]), &Prefix);
    let found = validated.rejected().iter().flat_map(Rejection::violations);
    found.map(|violation| violation.problem().clone()).collect()
}

#[cfg(test)]
fn with_nodes(nodes: Vec<TailnetNode>) -> StackPolicy {
    StackPolicy::new(TailnetNodes::new(nodes), app_tags(), StackState::Active)
}

#[cfg(test)]
fn service_with(name: &str, networking: aegis_domain::Networking) -> Service {
    Service::new(ServiceName::new(name).unwrap(), ServiceSource::default())
        .with_networking(networking)
}

#[test]
fn a_route_to_a_service_the_compose_file_defines_passes() {
    let policy = with_nodes(vec![routed("web", &[("/", "web")])]);
    assert_eq!(problems_of(policy, plain(&["web"]), &[]), []);
}

#[test]
fn a_route_to_a_service_the_compose_file_lacks_is_a_violation() {
    let policy = with_nodes(vec![routed("web", &[("/", "api")])]);
    let found = problems_of(policy, plain(&["web"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::UnknownNodeService { node, service, key }]
            if node.as_str() == "web" && service.as_str() == "api"
                && key.to_string() == "nodes.web.routes[0].service"
    ));
}

#[test]
fn a_joined_service_the_compose_file_lacks_is_a_violation() {
    let policy = with_nodes(vec![joined("sharefile", &["nfs"])]);
    let found = problems_of(policy, plain(&["web"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::UnknownNodeService { .. }]
    ));
}

#[test]
fn a_joined_service_with_its_own_network_is_a_violation() {
    let policy = with_nodes(vec![joined("sharefile", &["nfs"])]);
    let services = vec![service_with("nfs", aegis_domain::Networking::Own)];
    let found = problems_of(policy, services, &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::OwnNetworkOnNodeService { .. }]
    ));
}

#[test]
fn every_joined_service_of_a_node_is_checked_for_its_own_network() {
    let policy = with_nodes(vec![joined("sharefile", &["nfs", "timemachine"])]);
    let services = vec![
        service_with("nfs", aegis_domain::Networking::Own),
        service_with("timemachine", aegis_domain::Networking::Own),
    ];
    assert_eq!(problems_of(policy, services, &[]).len(), 2);
}

#[test]
fn a_service_beside_the_joined_ones_may_set_its_own_network() {
    let policy = with_nodes(vec![joined("sharefile", &["nfs"])]);
    let services = vec![
        service_with("nfs", aegis_domain::Networking::Default),
        service_with("other", aegis_domain::Networking::Own),
    ];
    assert_eq!(problems_of(policy, services, &[]), []);
}

#[test]
fn a_routed_service_with_its_own_network_is_not_a_violation() {
    let policy = with_nodes(vec![routed("web", &[("/", "web")])]);
    let services = vec![service_with("web", aegis_domain::Networking::Own)];
    assert_eq!(problems_of(policy, services, &[]), []);
}

#[test]
fn several_nodes_with_several_routes_and_services_pass() {
    let policy = with_nodes(vec![
        routed(
            "monitoring",
            &[("/grafana", "grafana"), ("/prometheus", "prometheus")],
        ),
        joined("sharefile", &["nfs", "timemachine"]),
        routed("admin", &[("/", "admin")]),
    ]);
    let services = plain(&["grafana", "prometheus", "nfs", "timemachine", "admin"]);
    assert_eq!(problems_of(policy, services, &[]), []);
}

#[test]
fn a_node_with_neither_routes_nor_services_is_a_violation() {
    let policy = with_nodes(vec![TailnetNode::new(label("empty"))]);
    let found = problems_of(policy, plain(&["web"]), &[]);
    assert!(matches!(found.as_slice(), [Problem::EmptyNode { node }] if node.as_str() == "empty"));
}

#[test]
fn a_node_that_only_advertises_is_not_empty() {
    let exit = TailnetNode::new(label("proxy")).with_exit_node(ExitNode::Offered);
    let subnet = TailnetNode::new(label("lan"))
        .with_advertised_routes(Cidrs::new(vec![Cidr::new("10.0.0.0/24").unwrap()]));
    let found = problems_of(with_nodes(vec![exit, subnet]), plain(&["web"]), &[]);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_network_advertised_twice_is_a_violation() {
    let network = || Cidr::new("10.0.0.0/24").unwrap();
    let node = TailnetNode::new(label("lan"))
        .with_advertised_routes(Cidrs::new(vec![network(), network()]));
    let found = problems_of(with_nodes(vec![node]), plain(&["web"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::DuplicateAdvertisedRoute { node, network, key }]
            if node.as_str() == "lan"
                && network.as_str() == "10.0.0.0/24"
                && key.to_string() == "nodes.lan.advertise_routes[1]"
    ));
}

#[test]
fn two_routes_of_a_node_for_the_same_path_are_a_violation() {
    let policy = with_nodes(vec![routed("web", &[("/a", "web"), ("/a", "web")])]);
    let found = problems_of(policy, plain(&["web"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::DuplicateRoutePath { path, key, .. }]
            if path.as_str() == "/a" && key.to_string() == "nodes.web.routes[1].path"
    ));
}

#[test]
fn the_same_path_on_two_nodes_is_not_a_duplicate() {
    let policy = with_nodes(vec![
        routed("one", &[("/a", "web")]),
        routed("two", &[("/a", "web")]),
    ]);
    assert_eq!(problems_of(policy, plain(&["web"]), &[]), []);
}

#[test]
fn a_service_joined_to_two_nodes_is_a_violation() {
    let policy = with_nodes(vec![joined("one", &["nfs"]), joined("two", &["nfs"])]);
    let found = problems_of(policy, plain(&["nfs"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::ServiceInTwoNodes { service }] if service.as_str() == "nfs"
    ));
}

#[test]
fn a_service_that_is_routed_to_and_joined_to_a_node_is_a_violation() {
    let policy = with_nodes(vec![
        routed("web", &[("/", "app")]),
        joined("raw", &["app"]),
    ]);
    let found = problems_of(policy, plain(&["app"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::RoutedServiceJoinsNode { service }] if service.as_str() == "app"
    ));
}

#[test]
fn a_stack_with_nodes_may_not_define_the_services_aegis_injects_for_them() {
    let policy = with_nodes(vec![routed("web", &[("/", "web")])]);
    let services = plain(&["web", "tailscale-web", "caddy-web"]);
    let found = problems_of(policy, services, &[]);
    assert_eq!(found.len(), 2);
    assert!(
        found
            .iter()
            .all(|problem| matches!(problem, Problem::ReservedSidecarService { .. }))
    );
}

#[test]
fn a_route_to_an_injected_sidecar_is_a_violation() {
    let policy = with_nodes(vec![routed("web", &[("/", "tailscale-web")])]);
    let found = problems_of(policy, plain(&["web"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::UnknownNodeService { service, .. }] if service.as_str() == "tailscale-web"
    ));
}

#[test]
fn a_service_named_tailscale_is_free_when_no_node_owns_the_name() {
    let policy = with_nodes(vec![routed("web", &[("/", "web")])]);
    let services = plain(&["web", "tailscale", "caddy", "tailscale-other"]);
    assert_eq!(problems_of(policy, services, &[]), []);
}

#[test]
fn a_stack_without_nodes_may_define_a_service_called_caddy() {
    let outcome = outcome_of(Service::new(
        ServiceName::new("caddy").unwrap(),
        ServiceSource::default(),
    ))
    .unwrap();
    let validated = validate_desired_state(&outcome, &Memory::with(&[]), &Prefix);
    assert!(validated.rejected().is_empty());
}

#[test]
fn a_stack_with_nodes_may_not_declare_the_sidecar_volumes_of_its_nodes() {
    let policy = with_nodes(vec![routed("web", &[("/", "web")])]);
    let volumes = [
        "tailscale-state-web",
        "tailscale-socket-web",
        "tailscale-state",
        "data",
    ];
    let found = problems_of(policy, plain(&["web"]), &volumes);
    assert_eq!(found.len(), 2);
    assert!(
        found
            .iter()
            .all(|problem| matches!(problem, Problem::ReservedSidecarVolume { .. }))
    );
}

#[cfg(test)]
fn tagged(tags: &str, nodes: Vec<TailnetNode>) -> Vec<Problem> {
    let tags = TailnetTags::parse_list(tags).unwrap();
    let policy = StackPolicy::new(TailnetNodes::new(nodes), tags, StackState::Active);
    problems_of(policy, plain(&["web"]), &[])
}

#[cfg(test)]
fn one_node() -> Vec<TailnetNode> {
    vec![routed("web", &[("/", "web")])]
}

#[test]
fn a_stack_with_nodes_and_no_tags_is_a_violation() {
    assert_eq!(
        tagged("", one_node()),
        vec![Problem::MissingTailnetTags { node: label("web") }]
    );
}

#[test]
fn a_stack_with_nodes_and_a_tag_passes() {
    assert_eq!(tagged("tag:app", one_node()), []);
}

#[test]
fn a_stack_without_a_node_needs_no_tags() {
    assert_eq!(tagged("", Vec::new()), []);
}

#[test]
fn a_reserved_role_tag_is_a_violation_once_for_every_node_that_carries_it() {
    let nodes = vec![routed("one", &[("/", "web")]), joined("two", &["web"])];
    let found = tagged("tag:app,tag:aegis-agent", nodes);
    assert!(found
        .iter()
        .any(|problem| matches!(problem, Problem::ReservedTailnetTag { tag, .. } if tag.as_str() == "tag:aegis-agent")));
    assert_eq!(
        found
            .iter()
            .filter(|problem| matches!(problem, Problem::ReservedTailnetTag { .. }))
            .count(),
        2
    );
}

#[test]
fn tags_without_a_node_are_one_violation_whatever_the_tags_are() {
    for tags in ["tag:app", "tag:aegis-agent", "tag:app,tag:web"] {
        assert_eq!(
            tagged(tags, Vec::new()),
            vec![Problem::TagsWithoutNode],
            "{tags}"
        );
    }
}

#[test]
fn every_reserved_role_tag_is_reported() {
    let found = tagged("tag:aegis-agent,tag:aegis-controller", one_node());
    assert_eq!(found.len(), 2);
}

#[test]
fn a_service_routed_on_two_nodes_is_not_a_violation() {
    let policy = with_nodes(vec![
        routed("one", &[("/", "web")]),
        routed("two", &[("/", "web")]),
    ]);
    assert_eq!(problems_of(policy, plain(&["web"]), &[]), []);
}

#[test]
fn a_service_routed_and_joined_on_the_same_node_is_a_violation() {
    let node = routed("web", &[("/", "app")]).with_join(ServiceNames::new(vec![name("app")]));
    let found = problems_of(with_nodes(vec![node]), plain(&["app"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::RoutedServiceJoinsNode { .. }]
    ));
}

#[cfg(test)]
fn node_tagged(node: TailnetNode, tags: &str) -> TailnetNode {
    node.with_tags(TailnetTags::parse_list(tags).unwrap())
}

#[test]
fn a_node_with_its_own_tags_needs_no_stack_tags() {
    let nodes = vec![node_tagged(routed("web", &[("/", "web")]), "tag:web")];
    assert_eq!(tagged("", nodes), []);
}

#[test]
fn a_node_with_empty_tags_is_a_violation_even_when_the_stack_has_tags() {
    let nodes = vec![node_tagged(routed("web", &[("/", "web")]), "")];
    assert_eq!(
        tagged("tag:app", nodes),
        vec![Problem::EmptyNodeTags { node: label("web") }]
    );
}

#[test]
fn only_the_node_without_an_effective_tag_is_reported() {
    let nodes = vec![
        node_tagged(routed("one", &[("/", "web")]), "tag:web"),
        routed("two", &[("/", "web")]),
    ];
    assert_eq!(
        tagged("", nodes),
        vec![Problem::MissingTailnetTags { node: label("two") }]
    );
}

#[test]
fn a_reserved_tag_on_a_node_is_reported_for_that_node_alone() {
    let nodes = vec![
        node_tagged(routed("one", &[("/", "web")]), "tag:aegis-controller"),
        routed("two", &[("/", "web")]),
    ];
    let found = tagged("tag:app", nodes);
    assert!(matches!(
        found.as_slice(),
        [Problem::ReservedTailnetTag { node, .. }] if node.as_str() == "one"
    ));
}

#[test]
fn a_reserved_stack_tag_a_node_replaces_is_not_reported() {
    let nodes = vec![node_tagged(routed("web", &[("/", "web")]), "tag:web")];
    assert_eq!(tagged("tag:aegis-agent", nodes), []);
}

#[test]
fn an_empty_node_without_an_effective_tag_is_reported_for_both_problems() {
    let found = tagged("", vec![TailnetNode::new(label("bare"))]);
    assert!(found.contains(&Problem::EmptyNode {
        node: label("bare")
    }));
    assert!(found.contains(&Problem::MissingTailnetTags {
        node: label("bare")
    }));
}

#[test]
fn an_empty_node_with_empty_own_tags_is_reported_for_both_problems() {
    let found = tagged(
        "tag:app",
        vec![node_tagged(TailnetNode::new(label("bare")), "")],
    );
    assert!(found.contains(&Problem::EmptyNode {
        node: label("bare")
    }));
    assert!(found.contains(&Problem::EmptyNodeTags {
        node: label("bare")
    }));
}

#[cfg(test)]
fn backing_up(volumes: &[&str], pre_service: Option<&str>) -> StackPolicy {
    use aegis_domain::{
        ArgWord, Argv, BackupPolicy, Consistency, Interval, Keep, PreCommand, Recipient,
        Recipients, Schedule, VolumeNames,
    };
    let schedule = Schedule::new(Interval::parse("1h").unwrap(), Keep::new(1).unwrap());
    let keys = Recipients::new(vec![Recipient::new("age1abc").unwrap()]);
    let names = volumes.iter().map(|text| VolumeName::new(*text).unwrap());
    let destination = HostPath::new("/srv/backup").unwrap();
    let backup = BackupPolicy::new(destination, schedule, keys)
        .backing_up(VolumeNames::new(names.collect()));
    let backup = match pre_service {
        Some(name) => {
            let word = ArgWord::new("true").unwrap();
            let pre = PreCommand::new(ServiceName::new(name).unwrap(), Argv::new(vec![word]));
            backup.with_consistency(Consistency::default().running(pre))
        }
        None => backup,
    };
    StackPolicy::default().with_backup(backup)
}

#[test]
fn a_backup_of_declared_volumes_and_a_known_service_is_valid() {
    let policy = backing_up(&["data"], Some("web"));
    assert_eq!(problems_of(policy, plain(&["web"]), &["data"]), []);
}

#[test]
fn a_backup_of_a_volume_the_compose_file_lacks_is_a_violation() {
    let policy = backing_up(&["data", "ghost"], None);
    let found = problems_of(policy, plain(&["web"]), &["data"]);
    assert_eq!(
        found,
        vec![Problem::UnknownBackupVolume {
            volume: VolumeName::new("ghost").unwrap()
        }]
    );
}

#[test]
fn a_backup_may_not_list_the_state_of_a_tailnet_node() {
    let nodes = vec![routed("web", &[("/", "web")])];
    let base = with_nodes(nodes);
    let backup = backing_up(&["tailscale-state-web"], None)
        .backup()
        .unwrap()
        .clone();
    let found = problems_of(
        base.with_backup(backup),
        plain(&["web"]),
        &["tailscale-state-web"],
    );
    assert!(
        found
            .iter()
            .any(|problem| matches!(problem, Problem::ReservedBackupVolume { .. }))
    );
}

#[test]
fn a_pre_command_in_a_service_the_compose_file_lacks_is_a_violation() {
    let policy = backing_up(&["data"], Some("ghost"));
    let found = problems_of(policy, plain(&["web"]), &["data"]);
    assert_eq!(
        found,
        vec![Problem::UnknownBackupService {
            service: ServiceName::new("ghost").unwrap()
        }]
    );
}

#[cfg(test)]
fn via(hostname: &str, service: &str) -> TailnetNode {
    TailnetNode::new(label(hostname))
        .with_via(name(service))
        .with_exit_node(ExitNode::Offered)
}

#[cfg(test)]
fn vpn(name: &str, privileges: aegis_domain::Privileges) -> Service {
    service_with(name, aegis_domain::Networking::Default).with_privileges(privileges)
}

#[test]
fn a_node_via_a_service_with_the_vpn_grant_passes() {
    let policy = with_nodes(vec![via("proxy", "gluetun")]);
    let services = vec![
        vpn("gluetun", aegis_domain::Privileges::Narrow),
        service_with("web", aegis_domain::Networking::Default),
    ];
    assert_eq!(problems_of(policy, services, &[]), []);
}

#[test]
fn a_via_service_may_publish_ports_and_set_networks() {
    let policy = with_nodes(vec![via("proxy", "gluetun")]);
    let services = vec![service_with("gluetun", aegis_domain::Networking::Own)];
    assert_eq!(problems_of(policy, services, &[]), []);
}

#[test]
fn a_node_whose_via_the_compose_file_lacks_is_a_violation() {
    let policy = with_nodes(vec![via("proxy", "gluetun")]);
    let found = problems_of(policy, plain(&["web"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::UnknownNodeService { key, .. }] if key.to_string() == "nodes.proxy.via"
    ));
}

#[test]
fn a_node_with_via_and_routes_or_join_is_a_violation() {
    let routes = routed("proxy", &[("/", "web")]);
    for node in [routes, joined("proxy", &["web"])] {
        let found = problems_of(
            with_nodes(vec![node.with_via(name("gluetun"))]),
            plain(&["web", "gluetun"]),
            &[],
        );
        assert!(
            matches!(
                found.as_slice(),
                [Problem::ViaWithServices { key, .. }] if key.to_string() == "nodes.proxy.via"
            ),
            "{found:?}"
        );
    }
}

#[test]
fn a_via_service_that_sets_network_mode_is_a_violation() {
    let policy = with_nodes(vec![via("proxy", "gluetun")]);
    let services = vec![service_with("gluetun", aegis_domain::Networking::Mode)];
    let found = problems_of(policy, services, &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::ViaServiceJoinsNamespace { service }] if service.as_str() == "gluetun"
    ));
}

#[test]
fn a_via_service_with_wider_privileges_than_the_vpn_grant_is_a_violation() {
    let policy = with_nodes(vec![via("proxy", "gluetun")]);
    let services = vec![vpn("gluetun", aegis_domain::Privileges::Wide)];
    let found = problems_of(policy, services, &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::ViaServiceWide { service }] if service.as_str() == "gluetun"
    ));
}

#[test]
fn a_service_that_is_the_via_of_two_nodes_is_a_violation() {
    let nodes = vec![via("one", "gluetun"), via("two", "gluetun")];
    let found = problems_of(with_nodes(nodes), plain(&["gluetun"]), &[]);
    assert!(matches!(
        found.as_slice(),
        [Problem::ViaServiceShared { service }] if service.as_str() == "gluetun"
    ));
}

#[test]
fn a_via_service_that_another_node_joins_or_routes_to_is_a_violation() {
    for other in [
        joined("two", &["gluetun"]),
        routed("two", &[("/", "gluetun")]),
    ] {
        let nodes = vec![via("one", "gluetun"), other];
        let found = problems_of(with_nodes(nodes), plain(&["gluetun"]), &[]);
        assert!(
            found
                .iter()
                .any(|problem| matches!(problem, Problem::ViaServiceShared { .. })),
            "{found:?}"
        );
    }
}

#[test]
fn a_userspace_node_with_join_is_a_violation() {
    let node = joined("proxy", &["web"]).with_tunnel_mode(TunnelMode::Userspace);
    let found = problems_of(with_nodes(vec![node]), plain(&["web"]), &[]);
    assert_eq!(found.len(), 1, "{found:?}");
}
