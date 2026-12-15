//! What `aegis validate` says about the firewall backend of a tailnet node.

use aegis_application::{
    DirEntry, EncryptionCheck, EntryKind, EntryName, Outcome, Reason, RepoSource, SourceError,
    validate_desired_state,
};
use aegis_domain::{
    ComposeSource, ComposeSummary, DesiredState, ExitNode, FirewallMode, Host, HostName, NodeLabel,
    Problem, Rejection, Rejections, RepoPath, Service, ServiceName, ServiceSource, Services, Stack,
    StackDefinition, StackIdentity, StackKind, StackName, StackPolicy, StackState, Stacks,
    TailnetNode, TailnetNodes, TailnetTags, TunnelMode, Volumes,
};

#[cfg(test)]
struct Nothing;

#[cfg(test)]
impl RepoSource for Nothing {
    fn contains(&self, _path: &RepoPath) -> Result<bool, SourceError> {
        Ok(false)
    }

    fn list_dir(&self, _path: &RepoPath) -> Result<Vec<DirEntry>, SourceError> {
        Ok(vec![DirEntry::new(EntryName::new("x"), EntryKind::Other)])
    }

    fn read_file(&self, path: &RepoPath) -> Result<String, SourceError> {
        Err(SourceError::new(path.clone(), Reason::new(&"missing")))
    }
}

#[cfg(test)]
struct Plain;

#[cfg(test)]
impl EncryptionCheck for Plain {
    fn is_encrypted(&self, _file: &RepoPath, _text: &str) -> bool {
        false
    }
}

#[cfg(test)]
fn name(text: &str) -> ServiceName {
    ServiceName::new(text).unwrap()
}

#[cfg(test)]
/// The problems of a stack that defines `web` and runs `node`.
fn problems_of(node: TailnetNode) -> Vec<Problem> {
    let tags = TailnetTags::parse_list("tag:app").unwrap();
    let policy = StackPolicy::new(TailnetNodes::new(vec![node]), tags, StackState::Active);
    let services = Services::new(vec![Service::new(name("web"), ServiceSource::default())]);
    let compose = ComposeSummary::new(services, Volumes::default());
    let definition = StackDefinition::new(policy, ComposeSource::new("a\nb\n"), compose);
    let identity = StackIdentity::new(StackName::new("stack").unwrap(), StackKind::Host);
    let host = Host::new(
        HostName::new("host").unwrap(),
        Stacks::new(vec![Stack::new(identity, definition)]),
    );
    let state = DesiredState::new(aegis_domain::Hosts::new(vec![host]), Stacks::default());
    let outcome = Outcome::new(state, Rejections::default());
    let validated = validate_desired_state(&outcome, &Nothing, &Plain);
    let found = validated.rejected().iter().flat_map(Rejection::violations);
    found.map(|violation| violation.problem().clone()).collect()
}

#[cfg(test)]
fn exit(hostname: &str) -> TailnetNode {
    TailnetNode::new(NodeLabel::new(hostname).unwrap()).with_exit_node(ExitNode::Offered)
}

#[cfg(test)]
fn firewall_problems(found: &[Problem]) -> usize {
    let hits = found
        .iter()
        .filter(|problem| matches!(problem, Problem::FirewallWithUserspace { .. }));
    hits.count()
}

#[test]
#[cfg(test)]
fn a_userspace_node_that_picks_a_firewall_is_a_violation() {
    let node = exit("proxy")
        .with_tunnel_mode(TunnelMode::Userspace)
        .with_firewall(FirewallMode::Nftables);
    assert_eq!(firewall_problems(&problems_of(node)), 1);
}

#[test]
#[cfg(test)]
fn a_userspace_node_on_auto_and_a_kernel_node_with_a_firewall_are_valid() {
    let auto = exit("proxy").with_tunnel_mode(TunnelMode::Userspace);
    let kernel = exit("edge").with_firewall(FirewallMode::Nftables);
    assert_eq!(firewall_problems(&problems_of(auto)), 0);
    assert_eq!(problems_of(kernel), []);
}
