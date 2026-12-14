//! The rules for the devices and capabilities of a service (#178): what a stack must declare under
//! `[privileges.<service>]` in `aegis.toml`, and the ceiling a host puts on those declarations.

use aegis_domain::{
    Capabilities, Capability, Ceiling, DesiredState, Device, Devices, Elevation, Grant, Host,
    Hosts, Line, Location, Problem, Rejection, Rejections, RepoPath, Service, ServiceName, Stack,
    StackKind, Stacks, Violation, Violations,
};

use crate::loader::POLICY_FILE;
use crate::outcome::Outcome;
use crate::sidecar::{SIDECAR_CAPABILITY, TUN_DEVICE};

/// A problem with a service of the compose file.
pub(crate) struct Flagged {
    service: ServiceName,
    problem: Problem,
}

impl Flagged {
    pub(crate) const fn service(&self) -> &ServiceName {
        &self.service
    }

    pub(crate) fn into_problem(self) -> Problem {
        self.problem
    }
}

/// The grant of the tailscale sidecar: the TUN device and `NET_ADMIN`.
fn tunnel_grant() -> Grant {
    let devices = Device::new(TUN_DEVICE).into_iter().collect::<Devices>();
    let capabilities = Capability::new(SIDECAR_CAPABILITY)
        .into_iter()
        .collect::<Capabilities>();
    Grant::new(devices, capabilities)
}

/// What the compose file of `stack` asks for that its `aegis.toml` does not allow: a `privileged`
/// service, and the devices and capabilities a service asks for without declaring them.
///
/// A service that is the `via` of a node has the tunnel grant without declaring it, and so does
/// every service of a reserved stack. The `via` rules report a `via` service that asks for more.
pub(crate) fn undeclared(stack: &Stack) -> Vec<Flagged> {
    let services = stack.compose().services().iter();
    services
        .flat_map(|service| flag_service(stack, service))
        .collect()
}

fn flag_service(stack: &Stack, service: &Service) -> Vec<Flagged> {
    let name = service.name();
    let problems = [privileged(stack, service), undeclared_grant(stack, service)];
    let found = problems.into_iter().flatten();
    found
        .map(|problem| Flagged {
            service: name.clone(),
            problem,
        })
        .collect()
}

/// `privileged` is never allowed; the `via` rules report it for a `via` service.
fn privileged(stack: &Stack, service: &Service) -> Option<Problem> {
    let wide = service.elevation() == Elevation::Privileged && !goes_via(stack, service);
    wide.then(|| Problem::PrivilegedService {
        service: service.name().clone(),
    })
}

/// Whether a node of the stack goes out `via` the service.
fn goes_via(stack: &Stack, service: &Service) -> bool {
    let nodes = stack.policy().nodes().iter();
    nodes
        .into_iter()
        .any(|node| node.via() == Some(service.name()))
}

fn undeclared_grant(stack: &Stack, service: &Service) -> Option<Problem> {
    let free = goes_via(stack, service) || stack.kind() == StackKind::Reserved;
    let built_in = if free {
        tunnel_grant()
    } else {
        Grant::default()
    };
    let declared = stack.policy().privileges().for_service(service.name());
    let missing = service.requested().beyond(&built_in).beyond(&declared);
    (!missing.is_empty()).then(|| Problem::UndeclaredGrant {
        service: service.name().clone(),
        missing,
    })
}

/// The stacks of one host that passed the ceiling and the ones that did not.
struct Capped {
    host: Host,
    rejected: Rejections,
}

/// Move the stacks of the hosts that declare more than `ceiling` allows to the rejected ones.
///
/// It runs after the declaration rules, so a stack that already failed them keeps its
/// rejection and is not checked again.
#[must_use]
pub fn enforce_ceiling(outcome: &Outcome, ceiling: &Ceiling) -> Outcome {
    let state = outcome.state();
    let capped: Vec<Capped> = state
        .hosts()
        .iter()
        .map(|host| cap_host(host, ceiling))
        .collect();
    let mut rejected: Vec<Rejection> = outcome.rejected().iter().cloned().collect();
    let mut hosts = Vec::new();
    for each in capped {
        hosts.push(each.host);
        rejected.extend(each.rejected);
    }
    let rebuilt = DesiredState::new(Hosts::new(hosts), state.reserved().clone());
    let rebuilt = rebuilt.with_fleet_images(state.fleet_images().clone());
    let rebuilt = match state.fleet_source() {
        Some(text) => rebuilt.with_fleet_source(text.clone()),
        None => rebuilt,
    };
    Outcome::new(rebuilt, Rejections::new(rejected))
}

fn cap_host(host: &Host, ceiling: &Ceiling) -> Capped {
    let parent = RepoPath::hosts_root().listed(host.name().as_str());
    let mut kept = Vec::new();
    let mut rejected = Vec::new();
    for stack in host.stacks() {
        let dir = parent.listed(stack.name().as_str());
        match cap_stack(stack, dir, ceiling) {
            Ok(passed) => kept.push(passed.clone()),
            Err(rejection) => rejected.push(rejection),
        }
    }
    Capped {
        host: Host::new(host.name().clone(), Stacks::new(kept)),
        rejected: Rejections::new(rejected),
    }
}

fn cap_stack<'stack>(
    stack: &'stack Stack,
    dir: RepoPath,
    ceiling: &Ceiling,
) -> Result<&'stack Stack, Rejection> {
    let found = over_ceiling(stack, &dir, ceiling);
    if found.is_empty() {
        return Ok(stack);
    }
    Err(Rejection::new(dir, Violations::new(found)))
}

/// One violation for each `[privileges.<service>]` that declares more than `ceiling` allows.
fn over_ceiling(stack: &Stack, dir: &RepoPath, ceiling: &Ceiling) -> Vec<Violation> {
    let declarations = stack.policy().privileges().iter();
    let excess = |declared: &aegis_domain::ServiceGrant| {
        let excess = ceiling.exceeded_by(declared.grant());
        let problem = Problem::GrantOverCeiling {
            service: declared.service().clone(),
            excess,
        };
        let line: Option<Line> = declared.place().line();
        Violation::new(
            Location::file(dir.listed(POLICY_FILE)).on_line(line),
            problem,
        )
    };
    let over =
        |declared: &&aegis_domain::ServiceGrant| !ceiling.exceeded_by(declared.grant()).is_empty();
    declarations.filter(over).map(excess).collect()
}
