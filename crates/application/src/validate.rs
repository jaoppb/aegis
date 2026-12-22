//! The validation rules for a loaded stack: mounts, builds and encrypted secret files.

use std::collections::BTreeMap;

use aegis_domain::{
    Access, AegisRole, Build, Cidr, DeclaredPath, DesiredState, EnvFile, FileReference, FileRole,
    FirewallMode, Host, Hosts, KeyPath, Line, Location, Mount, Networking, NodeLabel, Place,
    Presence, Privileges, Problem, ReferenceKind, Rejection, Rejections, RepoPath, Route, Service,
    ServiceName, Stack, StackState, Stacks, TailnetNode, TailnetNodes, TailnetTag, TunnelMode,
    ValueError, Violation, Violations, VolumeName,
};

use crate::loader::{POLICY_FILE, unreadable};
use crate::outcome::Outcome;
use crate::privilege;
use crate::reserved::fleet_violations;
use crate::sidecar::{is_sidecar_service, is_sidecar_volume};
use crate::source::RepoSource;

const COMPOSE_FILE: &str = "compose.yaml";

/// Tells whether a file's text is SOPS-encrypted. It checks the format only and never decrypts.
pub trait EncryptionCheck {
    /// Whether `text`, the contents of `file`, carries SOPS metadata.
    fn is_encrypted(&self, file: &RepoPath, text: &str) -> bool;
}

/// The directories of the active stacks that declare each node hostname. Node names are shared by
/// the whole tailnet, so a hostname belongs to one of them.
struct Hostnames<'state>(BTreeMap<&'state NodeLabel, Vec<RepoPath>>);

/// A node hostname a stack declares and the stack's directory.
struct Claim<'state> {
    hostname: &'state NodeLabel,
    directory: RepoPath,
}

/// The claims of the stack under `parent`; a purged stack claims nothing.
fn claims_of<'state>(
    parent: &RepoPath,
    stack: &'state Stack,
) -> impl Iterator<Item = Claim<'state>> + use<'state> {
    let policy = stack.policy();
    let active = policy.state() == StackState::Active;
    let nodes = policy.nodes().iter().filter(move |_| active);
    let directory = parent.listed(stack.name().as_str());
    nodes.map(move |node| Claim {
        hostname: node.hostname(),
        directory: directory.clone(),
    })
}

fn claims_under(parent: RepoPath, stacks: &Stacks) -> impl Iterator<Item = Claim<'_>> {
    stacks
        .iter()
        .flat_map(move |stack| claims_of(&parent, stack))
}

fn claims_on(host: &Host) -> impl Iterator<Item = Claim<'_>> {
    let root = RepoPath::hosts_root().listed(host.name().as_str());
    claims_under(root, host.stacks())
}

impl<'state> Hostnames<'state> {
    /// The claims of every stack of `state`, those under `hosts/` and those under `aegis/`.
    fn across(state: &'state DesiredState) -> Self {
        let hosted = state.hosts().iter().flat_map(claims_on);
        let reserved = claims_under(RepoPath::reserved_root(), state.reserved());
        let mut found: BTreeMap<_, Vec<RepoPath>> = BTreeMap::new();
        let all = hosted.chain(reserved);
        all.for_each(|each| found.entry(each.hostname).or_default().push(each.directory));
        Self(found)
    }

    /// The other stacks that stop the stack in `directory` from having `hostname`; none when it
    /// does not claim it. A stack of `aegis/` yields only to another one of `aegis/`, so a commit
    /// to a host cannot stop Aegis's own stacks.
    fn rivals(&self, directory: &RepoPath, hostname: &NodeLabel) -> Vec<RepoPath> {
        let claimants = self.0.get(hostname).into_iter().flatten();
        let reserved = RepoPath::reserved_root();
        let own = directory.is_within(&reserved);
        let claims = claimants.clone().any(|each| each == directory);
        let others = claimants.filter(|each| claims && *each != directory);
        let counted = others.filter(|each| !own || each.is_within(&reserved));
        counted.cloned().collect()
    }
}

/// What every stack is judged against: the two ports and the node hostnames of the fleet.
#[derive(Clone, Copy)]
struct Rules<'rules> {
    source: &'rules dyn RepoSource,
    check: &'rules dyn EncryptionCheck,
    hostnames: &'rules Hostnames<'rules>,
}

/// A stack being checked and where it lives.
struct Context<'ctx> {
    rules: Rules<'ctx>,
    stack: &'ctx Stack,
    dir: RepoPath,
}

/// A file a compose file points at.
struct Reference<'file> {
    path: &'file RepoPath,
    role: FileRole,
    presence: Presence,
}

/// The stacks that passed and the ones that did not.
struct Judged {
    kept: Stacks,
    rejected: Rejections,
}

/// Check every stack of `outcome` against the rules and move the failing ones to its rejections.
///
/// Stacks that were already rejected stay rejected, so the result lists every problem found.
#[must_use]
pub fn validate_desired_state(
    outcome: &Outcome,
    source: &dyn RepoSource,
    check: &dyn EncryptionCheck,
) -> Outcome {
    let state = outcome.state();
    let hostnames = Hostnames::across(state);
    let rules = Rules {
        source,
        check,
        hostnames: &hostnames,
    };
    let mut hosts = Vec::new();
    let mut rejected: Vec<Rejection> = Vec::new();
    for host in state.hosts() {
        let result = judge_host(rules, host);
        hosts.push(Host::new(host.name().clone(), result.kept));
        rejected.extend(result.rejected);
    }
    let reserved = judge(rules, &RepoPath::reserved_root(), state.reserved());
    let reserved = judge_against_fleet(state, reserved);
    rejected.extend(reserved.rejected);
    let validated = DesiredState::new(Hosts::new(hosts), reserved.kept);
    let validated = validated.with_fleet_images(state.fleet_images().clone());
    let validated = match state.fleet_source() {
        Some(text) => validated.with_fleet_source(text.clone()),
        None => validated,
    };
    let earlier = outcome.rejected().iter().cloned();
    Outcome::new(validated, earlier.chain(rejected).collect())
}

fn judge_host(rules: Rules<'_>, host: &Host) -> Judged {
    let dir = RepoPath::hosts_root().listed(host.name().as_str());
    judge(rules, &dir, host.stacks())
}

fn judge(rules: Rules<'_>, parent: &RepoPath, stacks: &Stacks) -> Judged {
    let mut kept = Vec::new();
    let mut rejected = Vec::new();
    for stack in stacks {
        let dir = parent.listed(stack.name().as_str());
        match judge_stack(Context { rules, stack, dir }) {
            Ok(stack) => kept.push(stack.clone()),
            Err(rejection) => rejected.push(rejection),
        }
    }
    Judged {
        kept: Stacks::new(kept),
        rejected: Rejections::new(rejected),
    }
}

/// Move the reserved stacks that do not fit the fleet to the rejected ones.
fn judge_against_fleet(state: &DesiredState, judged: Judged) -> Judged {
    let mut kept = Vec::new();
    let mut rejected: Vec<Rejection> = judged.rejected.into_iter().collect();
    for stack in &judged.kept {
        match judge_fleet_stack(state, stack) {
            Ok(stack) => kept.push(stack.clone()),
            Err(rejection) => rejected.push(rejection),
        }
    }
    Judged {
        kept: Stacks::new(kept),
        rejected: Rejections::new(rejected),
    }
}

fn judge_fleet_stack<'stack>(
    state: &DesiredState,
    stack: &'stack Stack,
) -> Result<&'stack Stack, Rejection> {
    let violations = fleet_violations(state, stack);
    if violations.is_empty() {
        return Ok(stack);
    }
    let dir = RepoPath::reserved_root().listed(stack.name().as_str());
    Err(Rejection::new(dir, Violations::new(violations)))
}

fn judge_stack(context: Context<'_>) -> Result<&Stack, Rejection> {
    let violations = stack_violations(&context);
    if violations.is_empty() {
        return Ok(context.stack);
    }
    Err(Rejection::new(context.dir, Violations::new(violations)))
}

fn stack_violations(context: &Context<'_>) -> Vec<Violation> {
    let mut found = Vec::new();
    for service in context.stack.compose().services() {
        found.extend(mount_violations(context, service));
        found.extend(build_violations(context, service));
    }
    found.extend(file_violations(context));
    found.extend(exposure_violations(context));
    found.extend(hostname_violations(context));
    found.extend(backup_violations(context));
    found.extend(privilege_violations(context));
    found
}

/// A node hostname another active stack declares too.
fn hostname_violations(context: &Context<'_>) -> Vec<Violation> {
    let nodes = context.stack.policy().nodes().iter();
    nodes
        .filter_map(|node| shared_hostname(context, node))
        .collect()
}

fn shared_hostname(context: &Context<'_>, node: &TailnetNode) -> Option<Violation> {
    let hostnames = context.rules.hostnames;
    let others = hostnames.rivals(&context.dir, node.hostname());
    if others.is_empty() {
        return None;
    }
    let problem = Problem::SharedHostname {
        node: node.hostname().clone(),
        others,
    };
    Some(context.policy_violation_at(problem, node.place()))
}

/// A `privileged` service, and devices and capabilities a service asks for without declaring
/// them under `[privileges.<service>]` in `aegis.toml`.
fn privilege_violations(context: &Context<'_>) -> Vec<Violation> {
    let flagged = privilege::undeclared(context.stack);
    let violation = |each: privilege::Flagged| {
        let needle = each.service().as_str().to_owned();
        context.violation(&needle, each.into_problem())
    };
    flagged.into_iter().map(violation).collect()
}

/// What `[backup]` gets wrong: a volume the compose file lacks or Aegis injects for a node, and a
/// `pre_command` in a service the compose file lacks.
fn backup_violations(context: &Context<'_>) -> Vec<Violation> {
    let Some(backup) = context.stack.policy().backup() else {
        return Vec::new();
    };
    let volumes = backup.volumes().iter();
    let problems = volumes.filter_map(|volume| backup_volume_problem(context, volume));
    let mut found: Vec<Violation> = problems
        .map(|problem| context.policy_violation(problem))
        .collect();
    found.extend(unknown_pre_command_service(context, backup));
    found
}

fn backup_volume_problem(context: &Context<'_>, volume: &VolumeName) -> Option<Problem> {
    let nodes = context.stack.policy().nodes();
    let declared = context.stack.compose().volumes();
    let volume = volume.clone();
    if is_sidecar_volume(volume.as_str(), nodes) {
        return Some(Problem::ReservedBackupVolume { volume });
    }
    let known = declared.iter().any(|each| *each == volume);
    (!known).then_some(Problem::UnknownBackupVolume { volume })
}

fn unknown_pre_command_service(
    context: &Context<'_>,
    backup: &aegis_domain::BackupPolicy,
) -> Option<Violation> {
    let service = backup.consistency().pre_command()?.service();
    let known = context.stack.compose().services();
    if known.iter().any(|each| each.name() == service) {
        return None;
    }
    let problem = Problem::UnknownBackupService {
        service: service.clone(),
    };
    Some(context.policy_violation(problem))
}

/// What the tailnet nodes of a stack get wrong: services the compose file lacks, joined services
/// that set a network of their own, services in two namespaces, and the services and volumes the
/// sidecars would collide with.
fn exposure_violations(context: &Context<'_>) -> Vec<Violation> {
    let policy = context.stack.policy();
    if policy.nodes().is_empty() {
        return dead_tags(context);
    }
    let mut found: Vec<Violation> = policy
        .nodes()
        .iter()
        .flat_map(|node| node_violations(context, node))
        .collect();
    found.extend(namespace_violations(context));
    found.extend(reserved_services(context));
    found.extend(reserved_volumes(context));
    found
}

fn node_violations(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let mut found = Vec::new();
    if node.is_empty() {
        let problem = Problem::EmptyNode {
            node: node.hostname().clone(),
        };
        found.push(context.policy_violation_at(problem, node.place()));
    }
    found.extend(tag_violations(context, node));
    found.extend(duplicate_paths(context, node));
    found.extend(duplicate_networks(context, node));
    found.extend(unknown_services(context, node));
    found.extend(joined_networks(context, node));
    found.extend(via_violations(context, node));
    found.extend(userspace_violations(context, node));
    found.extend(firewall_violations(context, node));
    found.extend(cert_violations(context, node));
    found
}

/// A `cert_owner` of a node that exports no certificate: nothing for it to own.
fn cert_violations(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let certs = node.certs();
    if certs.owner().is_none() || !certs.is_empty() {
        return Vec::new();
    }
    let problem = Problem::CertOwnerWithoutCerts {
        node: node.hostname().clone(),
        key: node_key(node).key("cert_owner"),
    };
    vec![context.policy_violation_at(problem, node.place())]
}

/// A userspace node cannot have joined services: they would need `tailscale0`.
fn userspace_violations(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let userspace = node.tunnel_mode() == TunnelMode::Userspace;
    if !userspace || node.join().is_empty() {
        return Vec::new();
    }
    let problem = Problem::UserspaceWithJoin {
        node: node.hostname().clone(),
        key: node_key(node).key("userspace"),
    };
    vec![context.policy_violation_at(problem, node.place())]
}

/// A userspace node has no firewall to drive, so it cannot pick one.
fn firewall_violations(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let userspace = node.tunnel_mode() == TunnelMode::Userspace;
    if !userspace || node.firewall() == FirewallMode::Auto {
        return Vec::new();
    }
    let problem = Problem::FirewallWithUserspace {
        node: node.hostname().clone(),
        key: node_key(node).key("firewall"),
    };
    vec![context.policy_violation_at(problem, node.place())]
}

/// What is wrong with a node's `via`: services it cannot be combined with, and a VPN service that
/// chains its namespace or asks for more than the TUN device and `NET_ADMIN`.
fn via_violations(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let Some(via) = node.via() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    if !node.routes().is_empty() || !node.join().is_empty() {
        let problem = Problem::ViaWithServices {
            node: node.hostname().clone(),
            key: node_key(node).key("via"),
        };
        found.push(context.policy_violation_at(problem, node.place()));
    }
    let services = context.stack.compose().services().iter();
    let declared = services.filter(|service| service.name() == via);
    for service in declared {
        found.extend(vpn_service_violations(context, service));
    }
    found
}

/// A VPN service owns its namespace, so it sets no `network_mode`, and its grant is the TUN device
/// and `NET_ADMIN`, nothing wider.
fn vpn_service_violations(context: &Context<'_>, service: &Service) -> Vec<Violation> {
    let name = service.name();
    let chained = service.networking() == Networking::Mode;
    let chain = Problem::ViaServiceJoinsNamespace {
        service: name.clone(),
    };
    let wide = service.privileges() == Privileges::Wide;
    let widen = Problem::ViaServiceWide {
        service: name.clone(),
    };
    let problems = [(chained, chain), (wide, widen)];
    let found = problems.into_iter().filter(|(present, _)| *present);
    found
        .map(|(_, problem)| context.violation(name.as_str(), problem))
        .collect()
}

/// Two routes of a node that serve the same path.
fn duplicate_paths(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let routes: Vec<&Route> = node.routes().iter().collect();
    let repeated = |(position, route): &(usize, &&Route)| {
        let earlier = routes.iter().take(*position);
        earlier
            .into_iter()
            .any(|before| before.path() == route.path())
    };
    let violation = |(position, route): (usize, &&Route)| {
        let key = node_key(node).key("routes").index(position).key("path");
        let problem = Problem::DuplicateRoutePath {
            node: node.hostname().clone(),
            path: route.path().clone(),
            key,
        };
        context.policy_violation_at(problem, route.place())
    };
    let later = routes.iter().enumerate().filter(repeated);
    later.map(violation).collect()
}

/// A network of a node's `advertise_routes` that an earlier entry already lists.
fn duplicate_networks(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let networks = node.advertised_routes().as_slice();
    let repeated = |(position, network): &(usize, &Cidr)| {
        networks
            .iter()
            .take(*position)
            .any(|before| before == *network)
    };
    let violation = |(position, network): (usize, &Cidr)| {
        let problem = Problem::DuplicateAdvertisedRoute {
            node: node.hostname().clone(),
            network: network.clone(),
            key: node_key(node).key("advertise_routes").index(position),
        };
        context.policy_violation_at(problem, node.place())
    };
    let later = networks.iter().enumerate().filter(repeated);
    later.map(violation).collect()
}

/// The key path of a node's table.
fn node_key(node: &TailnetNode) -> KeyPath {
    KeyPath::root().key("nodes").key(node.hostname().as_str())
}

/// A service a node names, where it names it and the line to blame.
struct Named<'node> {
    service: &'node ServiceName,
    key: KeyPath,
    place: Place,
}

/// The services a node routes to, then the ones that join it.
fn named_services(node: &TailnetNode) -> Vec<Named<'_>> {
    let via = node.via().map(|service| Named {
        service,
        key: node_key(node).key("via"),
        place: node.place(),
    });
    let routed = routed_services(node);
    let joined = joined_services(node);
    let exported = exported_services(node);
    let named = routed.into_iter().chain(joined).chain(via);
    named.chain(exported).collect()
}

fn routed_services(node: &TailnetNode) -> Vec<Named<'_>> {
    let base = node_key(node).key("routes");
    let routes = node.routes().iter().enumerate();
    routes
        .map(|(position, route)| Named {
            service: route.service(),
            key: base.index(position).key("service"),
            place: route.place(),
        })
        .collect()
}

fn joined_services(node: &TailnetNode) -> Vec<Named<'_>> {
    let base = node_key(node).key("join");
    let services = node.join().iter().enumerate();
    services
        .map(|(position, service)| Named {
            service,
            key: base.index(position),
            place: node.place(),
        })
        .collect()
}

/// The services a node exports its certificate files to.
fn exported_services(node: &TailnetNode) -> Vec<Named<'_>> {
    let base = node_key(node).key("certs");
    let services = node.certs().services().iter().enumerate();
    services
        .map(|(position, service)| Named {
            service,
            key: base.index(position),
            place: node.place(),
        })
        .collect()
}

/// Every service a node routes to or joins must be in the compose file.
fn unknown_services(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let known = context.stack.compose().services();
    let named = named_services(node).into_iter();
    let missing = named.filter(|name| known.iter().all(|service| service.name() != name.service));
    let violation = |name: Named<'_>| {
        let problem = Problem::UnknownNodeService {
            node: node.hostname().clone(),
            service: name.service.clone(),
            key: name.key,
        };
        context.policy_violation_at(problem, name.place)
    };
    missing.map(violation).collect()
}

/// A service that joins a node's namespace and sets a network of its own.
fn joined_networks(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let services = context.stack.compose().services().iter();
    let joined =
        services.filter(|service| node.join().iter().any(|joined| joined == service.name()));
    let own = joined.filter(|service| service.networking().is_own());
    own.map(|service| {
        let problem = Problem::OwnNetworkOnNodeService {
            service: service.name().clone(),
        };
        context.violation(service.name().as_str(), problem)
    })
    .collect()
}

/// A service has one network namespace, and a joined service has no compose name for Caddy to
/// reach.
fn namespace_violations(context: &Context<'_>) -> Vec<Violation> {
    let nodes = context.stack.policy().nodes();
    let joined: Vec<&ServiceName> = nodes.iter().flat_map(TailnetNode::join).collect();
    let twice = |(position, service): &(usize, &&ServiceName)| {
        joined
            .iter()
            .take(*position)
            .any(|earlier| earlier == *service)
    };
    let routed = nodes.iter().flat_map(TailnetNode::routes);
    let upstreams = routed.map(Route::service);
    let both = upstreams.filter(|service| joined.contains(service));
    let doubled = joined.iter().enumerate().filter(twice);
    let two = doubled.map(|(_, service)| Problem::ServiceInTwoNodes {
        service: (*service).clone(),
    });
    let mixed = both.map(|service| Problem::RoutedServiceJoinsNode {
        service: service.clone(),
    });
    let problems = two.chain(mixed).chain(shared_vpn_services(nodes));
    problems
        .map(|problem| context.policy_violation(problem))
        .collect()
}

/// A VPN service that is the `via` of two nodes, or that a node also joins or routes to.
fn shared_vpn_services(nodes: &TailnetNodes) -> Vec<Problem> {
    let vias: Vec<&ServiceName> = nodes.iter().filter_map(TailnetNode::via).collect();
    let routed = nodes
        .iter()
        .flat_map(TailnetNode::routes)
        .map(Route::service);
    let others: Vec<&ServiceName> = nodes
        .iter()
        .flat_map(TailnetNode::join)
        .chain(routed)
        .collect();
    let earlier = |(position, service): &(usize, &&ServiceName)| {
        vias.iter().take(*position).any(|before| before == *service)
    };
    let doubled = vias.iter().enumerate().filter(earlier);
    let doubled = doubled.map(|(_, service)| *service);
    let reused = vias.iter().copied().filter(|via| others.contains(via));
    let shared = doubled.chain(reused);
    let problem = |service: &ServiceName| Problem::ViaServiceShared {
        service: service.clone(),
    };
    shared.map(problem).collect()
}

/// Stack tags with no node to apply to are configuration that does nothing, so a typo hides.
fn dead_tags(context: &Context<'_>) -> Vec<Violation> {
    if context.stack.policy().tags().is_empty() {
        return Vec::new();
    }
    vec![context.policy_violation(Problem::TagsWithoutNode)]
}

/// A tailnet node needs at least one effective tag, and none of them may be an Aegis role tag.
fn tag_violations(context: &Context<'_>, node: &TailnetNode) -> Vec<Violation> {
    let hostname = node.hostname().clone();
    let tags = context.stack.policy().effective_tags(node);
    if tags.is_empty() {
        let problem = match node.own_tags() {
            Some(_) => Problem::EmptyNodeTags { node: hostname },
            None => Problem::MissingTailnetTags { node: hostname },
        };
        return vec![context.policy_violation_at(problem, node.place())];
    }
    let reserved = tags.iter().filter(|tag| AegisRole::is_role_tag(tag));
    let problem = |tag: &TailnetTag| Problem::ReservedTailnetTag {
        node: hostname.clone(),
        tag: tag.clone(),
    };
    reserved
        .map(|tag| context.policy_violation_at(problem(tag), node.place()))
        .collect()
}

fn reserved_services(context: &Context<'_>) -> Vec<Violation> {
    let services = context.stack.compose().services().iter();
    let nodes = context.stack.policy().nodes();
    let reserved = services.filter(|service| is_sidecar_service(service.name().as_str(), nodes));
    let violation = |service: &Service| {
        let problem = Problem::ReservedSidecarService {
            service: service.name().clone(),
        };
        context.violation(service.name().as_str(), problem)
    };
    reserved.map(violation).collect()
}

fn reserved_volumes(context: &Context<'_>) -> Vec<Violation> {
    let volumes = context.stack.compose().volumes().iter();
    let nodes = context.stack.policy().nodes();
    let reserved = volumes.filter(|volume| is_sidecar_volume(volume.as_str(), nodes));
    let violation = |volume: &VolumeName| {
        let problem = Problem::ReservedSidecarVolume {
            volume: volume.clone(),
        };
        context.violation(volume.as_str(), problem)
    };
    reserved.map(violation).collect()
}

impl Context<'_> {
    fn policy_violation(&self, problem: Problem) -> Violation {
        self.policy_violation_at(problem, Place::new(None))
    }

    fn policy_violation_at(&self, problem: Problem, place: Place) -> Violation {
        let file = self.dir.listed(POLICY_FILE);
        Violation::new(Location::file(file).on_line(place.line()), problem)
    }

    fn violation(&self, needle: &str, problem: Problem) -> Violation {
        let text = self.stack.compose_source().as_str();
        let file = self.dir.listed(COMPOSE_FILE);
        Violation::new(
            Location::file(file).on_line(Line::locating(text, needle)),
            problem,
        )
    }

    /// `relative`, a path from the compose file, resolved inside the stack directory.
    fn resolve(&self, relative: &RepoPath) -> Result<RepoPath, Violation> {
        let invalid =
            |reason: ValueError| self.violation(relative.as_str(), invalid_compose_path(&reason));
        self.dir.within(relative).map_err(invalid)
    }

    fn lookup(&self, full: &RepoPath) -> Result<bool, Violation> {
        let found = self.rules.source.contains(full);
        found.map_err(|error| unreadable(&error))
    }

    /// Whether `relative` exists in the repository.
    fn present(&self, relative: &RepoPath) -> Result<bool, Violation> {
        self.lookup(&self.resolve(relative)?)
    }
}

fn invalid_compose_path(reason: &ValueError) -> Problem {
    Problem::InvalidCompose {
        reason: reason.to_string(),
    }
}

fn mount_violations(context: &Context<'_>, service: &Service) -> Vec<Violation> {
    let mut found = Vec::new();
    for mount in service.mounts() {
        found.extend(undeclared_volume(context, service.name(), mount));
        found.extend(relative_mount(context, service.name(), mount));
    }
    found
}

fn undeclared_volume(
    context: &Context<'_>,
    service: &ServiceName,
    mount: &Mount,
) -> Option<Violation> {
    let Mount::Named { volume, .. } = mount else {
        return None;
    };
    if context
        .stack
        .compose()
        .volumes()
        .iter()
        .any(|known| known == volume)
    {
        return None;
    }
    let problem = Problem::UndeclaredVolume {
        service: service.clone(),
        volume: volume.clone(),
    };
    Some(context.violation(volume.as_str(), problem))
}

fn relative_mount(context: &Context<'_>, service: &ServiceName, mount: &Mount) -> Vec<Violation> {
    let Mount::Relative { source, access, .. } = mount else {
        return Vec::new();
    };
    let service = service.clone();
    let source_path = source.clone();
    let mut found = Vec::new();
    if *access != Access::ReadOnly {
        let problem = Problem::WritableRelativeMount {
            service: service.clone(),
            source: source_path.clone(),
        };
        found.push(context.violation(source.as_str(), problem));
    }
    let missing = Problem::MissingMountSource {
        service,
        source: source_path,
    };
    found.extend(absent(context, source, missing));
    found
}

/// A violation for `problem` when `path` is not in the repository, or when reading it fails.
fn absent(context: &Context<'_>, path: &RepoPath, problem: Problem) -> Option<Violation> {
    match context.present(path) {
        Ok(true) => None,
        Ok(false) => Some(context.violation(path.as_str(), problem)),
        Err(violation) => Some(violation),
    }
}

fn build_violations(context: &Context<'_>, service: &Service) -> Vec<Violation> {
    let Some(build) = service.source().build() else {
        return Vec::new();
    };
    let mut found = escaping_paths(context, service.name(), build);
    found.extend(missing_context(context, service.name(), build));
    found
}

/// The build context, the Dockerfile and the extra contexts that leave the stack directory.
fn escaping_paths(context: &Context<'_>, service: &ServiceName, build: &Build) -> Vec<Violation> {
    let context_path = Some(build.context()).filter(|path| path.inside_stack().is_none());
    let escaping_dockerfile = context_path.is_none() && build.dockerfile_escapes();
    let dockerfile = build.dockerfile().filter(|_| escaping_dockerfile);
    let extra = build
        .additional_contexts()
        .iter()
        .filter(|path| path.inside_stack().is_none());
    let outside = |path: &DeclaredPath| {
        let problem = Problem::BuildOutsideStack {
            service: service.clone(),
            path: path.clone(),
        };
        context.violation(path.as_str(), problem)
    };
    let paths = context_path.into_iter().chain(dockerfile).chain(extra);
    paths.map(outside).collect()
}

fn missing_context(
    context: &Context<'_>,
    service: &ServiceName,
    build: &Build,
) -> Option<Violation> {
    let inside = build.context_inside_stack()?;
    let problem = Problem::MissingBuildContext {
        service: service.clone(),
        context: inside.clone(),
    };
    absent(context, &inside, problem)
}

fn file_violations(context: &Context<'_>) -> Vec<Violation> {
    let compose = context.stack.compose();
    let mut found = Vec::new();
    let env_files = compose.services().iter().flat_map(Service::env_files);
    found.extend(env_files.filter_map(|file| secret_violation(context, &env_reference(file))));
    found.extend(implicit_env_violation(context));
    for file in compose.secret_files() {
        let reference = Reference {
            path: file.path(),
            role: FileRole::Secret,
            presence: Presence::Required,
        };
        found.extend(secret_violation(context, &reference));
    }
    found.extend(
        compose
            .referenced_files()
            .iter()
            .filter_map(|file| reference_violation(context, file)),
    );
    found
}

fn reference_violation(context: &Context<'_>, file: &FileReference) -> Option<Violation> {
    let path = file.path();
    if file.kind() != ReferenceKind::Config {
        let problem = Problem::UnvalidatedInclude { path: path.clone() };
        return Some(context.violation(path.as_str(), problem));
    }
    let problem = Problem::MissingFile {
        role: FileRole::Referenced,
        path: path.clone(),
    };
    absent(context, path, problem)
}

const fn env_reference(env_file: &EnvFile) -> Reference<'_> {
    Reference {
        path: env_file.path(),
        role: FileRole::EnvFile,
        presence: env_file.presence(),
    }
}

/// A violation when the file is missing (and required) or readable but not SOPS-encrypted.
fn secret_violation(context: &Context<'_>, reference: &Reference<'_>) -> Option<Violation> {
    let needle = reference.path.as_str();
    let full = match context.resolve(reference.path) {
        Ok(full) => full,
        Err(violation) => return Some(violation),
    };
    let present = match context.lookup(&full) {
        Ok(present) => present,
        Err(violation) => return Some(violation),
    };
    if !present {
        let problem = Problem::MissingFile {
            role: reference.role,
            path: reference.path.clone(),
        };
        return (reference.presence == Presence::Required)
            .then(|| context.violation(needle, problem));
    }
    let text = match context.rules.source.read_file(&full) {
        Ok(text) => text,
        Err(error) => return Some(unreadable(&error)),
    };
    let problem = Problem::NotEncrypted {
        path: reference.path.clone(),
    };
    (!context.rules.check.is_encrypted(&full, &text)).then(|| context.violation(needle, problem))
}

/// Compose reads a `.env` next to the compose file on its own, so it must be encrypted too unless
/// a service already lists it.
fn implicit_env_violation(context: &Context<'_>) -> Option<Violation> {
    let path = RepoPath::new(".env").ok()?;
    let listed = context
        .stack
        .compose()
        .services()
        .iter()
        .flat_map(Service::env_files)
        .any(|file| file.path().as_str().trim_start_matches("./") == ".env");
    if listed {
        return None;
    }
    let reference = Reference {
        path: &path,
        role: FileRole::EnvFile,
        presence: Presence::Optional,
    };
    secret_violation(context, &reference)
}
