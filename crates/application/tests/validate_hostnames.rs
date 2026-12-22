//! What `aegis validate` says about a node hostname that several stacks declare.

use aegis_application::{
    DirEntry, EncryptionCheck, EntryKind, EntryName, Outcome, Reason, RepoSource, SourceError,
    validate_desired_state,
};
use aegis_domain::{
    ComposeSource, ComposeSummary, DesiredState, Host, HostName, Hosts, NodeLabel, Rejection,
    Rejections, RepoPath, Service, ServiceName, ServiceSource, Services, Stack, StackDefinition,
    StackIdentity, StackKind, StackName, StackPolicy, StackState, Stacks, TailnetNode,
    TailnetNodes, TailnetTags, Volumes,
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

/// A policy in `state` with a node for each of `hostnames`, tagged `tags`.
#[cfg(test)]
fn policy(hostnames: &[&str], tags: &str, state: StackState) -> StackPolicy {
    let nodes = hostnames.iter().map(|hostname| {
        let services = std::iter::once(ServiceName::new("web").unwrap()).collect();
        TailnetNode::new(NodeLabel::new(*hostname).unwrap()).with_join(services)
    });
    let tags = TailnetTags::parse_list(tags).unwrap();
    StackPolicy::new(TailnetNodes::new(nodes.collect()), tags, state)
}

/// A stack called `name` that declares `policy`.
#[cfg(test)]
fn stack(name: &str, policy: StackPolicy) -> Stack {
    let web = ServiceName::new("web").unwrap();
    let services = Services::new(vec![Service::new(web, ServiceSource::default())]);
    let compose = ComposeSummary::new(services, Volumes::default());
    let definition = StackDefinition::new(policy, ComposeSource::new("a\nb\n"), compose);
    let identity = StackIdentity::new(StackName::new(name).unwrap(), StackKind::Host);
    Stack::new(identity, definition)
}

/// An active stack called `name` with one node `vault`.
#[cfg(test)]
fn vault(name: &str) -> Stack {
    stack(name, policy(&["vault"], "tag:app", StackState::Active))
}

#[cfg(test)]
fn host(name: &str, stacks: Vec<Stack>) -> Host {
    Host::new(HostName::new(name).unwrap(), Stacks::new(stacks))
}

/// The rejections of a repository with `hosts` and the `reserved` stacks of `aegis/`.
#[cfg(test)]
fn rejected(hosts: Vec<Host>, reserved: Vec<Stack>) -> Vec<Rejection> {
    let state = DesiredState::new(Hosts::new(hosts), Stacks::new(reserved));
    let outcome = Outcome::new(state, Rejections::default());
    let validated = validate_desired_state(&outcome, &Nothing, &Plain);
    validated.rejected().iter().cloned().collect()
}

#[cfg(test)]
fn directories(found: &[Rejection]) -> Vec<String> {
    found
        .iter()
        .map(|each| each.directory().to_string())
        .collect()
}

#[cfg(test)]
fn messages(found: &Rejection) -> Vec<String> {
    let violations = found.violations().iter();
    violations.map(ToString::to_string).collect()
}

#[test]
fn two_stacks_that_declare_one_hostname_are_both_rejected_and_name_each_other() {
    let hosts = vec![
        host("box", vec![vault("one")]),
        host("nas", vec![vault("two")]),
    ];
    let found = rejected(hosts, Vec::new());
    assert_eq!(directories(&found), ["hosts/box/one", "hosts/nas/two"]);
    assert_eq!(
        messages(&found[0]),
        [
            "hosts/box/one/aegis.toml: node `vault` of aegis.toml is also declared by `hosts/nas/two`: a hostname belongs to one active stack, so rename the node or purge a stack"
        ]
    );
    assert!(messages(&found[1])[0].contains("`hosts/box/one`"));
}

#[test]
fn equal_and_different_tags_are_rejected_alike() {
    let other = stack("two", policy(&["vault"], "tag:db", StackState::Active));
    let found = rejected(vec![host("box", vec![vault("one"), other])], Vec::new());
    assert_eq!(directories(&found), ["hosts/box/one", "hosts/box/two"]);
}

#[test]
fn each_of_three_claimants_names_the_two_others() {
    let stacks = vec![vault("one"), vault("three"), vault("two")];
    let found = rejected(vec![host("box", stacks)], Vec::new());
    assert_eq!(found.len(), 3);
    assert!(messages(&found[0])[0].contains("`hosts/box/three`, `hosts/box/two`"));
}

#[test]
fn a_purged_stack_claims_no_hostname() {
    let purged = stack("old", policy(&["vault"], "tag:app", StackState::Purged));
    let found = rejected(vec![host("box", vec![purged, vault("one")])], Vec::new());
    assert_eq!(directories(&found), Vec::<String>::new());
}

#[test]
fn a_stack_rejected_for_another_rule_still_claims_its_hostname() {
    let empty = stack(
        "two",
        policy(&["vault"], "tag:aegis-agent", StackState::Active),
    );
    let found = rejected(vec![host("box", vec![vault("one"), empty])], Vec::new());
    assert_eq!(directories(&found), ["hosts/box/one", "hosts/box/two"]);
    assert_eq!(found[1].violations().len(), 2);
}

#[test]
fn a_clash_with_a_stack_of_aegis_rejects_only_the_stack_of_the_host() {
    let found = rejected(vec![host("box", vec![vault("one")])], vec![vault("own")]);
    assert_eq!(directories(&found), ["hosts/box/one"]);
    assert!(messages(&found[0])[0].contains("`aegis/own`"));
}

#[test]
fn two_stacks_of_aegis_that_declare_one_hostname_are_both_rejected() {
    let found = rejected(Vec::new(), vec![vault("one"), vault("two")]);
    assert_eq!(directories(&found), ["aegis/one", "aegis/two"]);
}

#[test]
fn only_the_shared_hostname_of_a_stack_is_reported() {
    let both = stack(
        "two",
        policy(&["notes", "vault"], "tag:app", StackState::Active),
    );
    let found = rejected(vec![host("box", vec![vault("one"), both])], Vec::new());
    let reported = messages(&found[1]);
    let shared = reported.iter().filter(|each| each.contains("declared by"));
    assert_eq!(shared.count(), 1, "{reported:?}");
}

#[test]
fn distinct_hostnames_pass() {
    let other = stack("two", policy(&["notes"], "tag:app", StackState::Active));
    let found = rejected(vec![host("box", vec![vault("one"), other])], Vec::new());
    assert_eq!(directories(&found), Vec::<String>::new());
}
