//! What `aegis validate` says about the certificate export of a tailnet node.

use aegis_application::{
    DirEntry, EncryptionCheck, EntryKind, EntryName, Outcome, Reason, RepoSource, SourceError,
    validate_desired_state,
};
use aegis_domain::{
    CertExport, CertOwner, ComposeSource, ComposeSummary, DesiredState, Host, HostName, NodeLabel,
    Problem, Rejection, Rejections, RepoPath, Service, ServiceName, ServiceSource, Services, Stack,
    StackDefinition, StackIdentity, StackKind, StackName, StackPolicy, StackState, Stacks,
    TailnetNode, TailnetNodes, TailnetTags, Volumes,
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
fn joined() -> TailnetNode {
    let services = std::iter::once(name("web")).collect();
    TailnetNode::new(NodeLabel::new("proxy").unwrap()).with_join(services)
}

#[test]
#[cfg(test)]
fn a_certs_service_that_compose_lacks_is_a_violation() {
    let export = CertExport::to_services(std::iter::once(name("ghost")).collect());
    let found = problems_of(joined().with_certs(export));
    assert_eq!(found.len(), 1, "{found:?}");
}

#[test]
#[cfg(test)]
fn a_certs_service_that_compose_defines_is_accepted() {
    let export = CertExport::to_services(std::iter::once(name("web")).collect());
    assert_eq!(problems_of(joined().with_certs(export)), vec![]);
}

#[test]
#[cfg(test)]
fn a_cert_owner_without_certs_is_a_violation() {
    let owner = CertOwner::new("1000:1000").unwrap();
    let found = problems_of(joined().with_certs(CertExport::default().owned_by(owner)));
    assert_eq!(found.len(), 1, "{found:?}");
}
