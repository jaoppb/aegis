//! Which advertised routes and exit nodes wait for the tailnet, through an in-memory ledger.

use std::future::{Future, ready};

use aegis_application::{
    Approval, Approvals, Ledger, Placement, Reach, RouteLedger, Standing, TailnetError, Waiting,
};
use aegis_domain::{
    Cidr, Cidrs, ComposeSource, ComposeSummary, DesiredState, ExitNode, Host, HostName, Hosts,
    NodeLabel, Services, Stack, StackDefinition, StackIdentity, StackKind, StackName, StackPolicy,
    StackState, Stacks, TailnetNode, TailnetNodes, TailnetTags, Volumes,
};

struct Memory(Result<Ledger, TailnetError>);

impl RouteLedger for Memory {
    fn ledger(&self) -> impl Future<Output = Result<Ledger, TailnetError>> + Send {
        ready(self.0.clone())
    }
}

#[cfg(test)]
fn networks(texts: &[&str]) -> Cidrs {
    Cidrs::new(texts.iter().map(|text| Cidr::new(*text).unwrap()).collect())
}

#[cfg(test)]
fn reach(exit: ExitNode, texts: &[&str]) -> Reach {
    Reach::new(exit, networks(texts))
}

#[cfg(test)]
fn standing(name: &str, advertised: Reach, approved: Reach) -> Standing {
    Standing::new(NodeLabel::new(name).unwrap(), advertised, approved)
}

#[cfg(test)]
fn node(name: &str, exit: ExitNode, texts: &[&str]) -> TailnetNode {
    TailnetNode::new(NodeLabel::new(name).unwrap())
        .with_exit_node(exit)
        .with_advertised_routes(networks(texts))
}

#[cfg(test)]
fn desired(nodes: Vec<TailnetNode>, state: StackState) -> DesiredState {
    let policy = StackPolicy::new(TailnetNodes::new(nodes), TailnetTags::default(), state);
    let compose = ComposeSummary::new(Services::default(), Volumes::default());
    let definition = StackDefinition::new(policy, ComposeSource::new("x"), compose);
    let identity = StackIdentity::new(StackName::new("vpn").unwrap(), StackKind::Host);
    let stacks = Stacks::new(vec![Stack::new(identity, definition)]);
    let host = Host::new(HostName::new("box").unwrap(), stacks);
    DesiredState::new(Hosts::new(vec![host]), Stacks::default())
}

#[cfg(test)]
fn waiting(node: &str, kind: Approval) -> Waiting {
    let (host, stack) = (
        HostName::new("box").unwrap(),
        StackName::new("vpn").unwrap(),
    );
    Waiting::new(
        Placement::new(host, stack),
        NodeLabel::new(node).unwrap(),
        kind,
    )
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn found(ledger: Ledger, state: &DesiredState) -> Vec<Waiting> {
    let approvals = Approvals::new(Memory(Ok(ledger)));
    block_on(approvals.waiting(state))
        .unwrap()
        .iter()
        .cloned()
        .collect()
}

#[test]
fn advertised_routes_the_tailnet_has_not_approved_wait() {
    let state = desired(
        vec![node("gate", ExitNode::Declined, &["10.0.0.0/24"])],
        StackState::Active,
    );
    let ledger = Ledger::new(vec![standing(
        "gate",
        reach(ExitNode::Declined, &["10.0.0.0/24"]),
        reach(ExitNode::Declined, &[]),
    )]);
    assert_eq!(
        found(ledger, &state),
        vec![waiting("gate", Approval::Routes)]
    );
}

#[test]
fn an_unapproved_exit_node_waits_and_approved_routes_do_not() {
    let state = desired(
        vec![node("gate", ExitNode::Offered, &["10.0.0.0/24"])],
        StackState::Active,
    );
    let ledger = Ledger::new(vec![standing(
        "gate",
        reach(ExitNode::Offered, &["10.0.0.0/24"]),
        reach(ExitNode::Declined, &["10.0.0.0/24"]),
    )]);
    assert_eq!(
        found(ledger, &state),
        vec![waiting("gate", Approval::ExitNode)]
    );
}

#[test]
fn everything_approved_waits_for_nothing() {
    let state = desired(
        vec![node("gate", ExitNode::Offered, &["10.0.0.0/24"])],
        StackState::Active,
    );
    let both = reach(ExitNode::Offered, &["10.0.0.0/24"]);
    let ledger = Ledger::new(vec![standing("gate", both.clone(), both)]);
    assert_eq!(found(ledger, &state), Vec::<Waiting>::new());
}

#[test]
fn a_node_that_has_not_advertised_yet_is_not_waiting() {
    let state = desired(
        vec![node("gate", ExitNode::Offered, &["10.0.0.0/24"])],
        StackState::Active,
    );
    let none = reach(ExitNode::Declined, &[]);
    let ledger = Ledger::new(vec![standing("gate", none.clone(), none)]);
    assert_eq!(found(ledger, &state), Vec::<Waiting>::new());
}

#[test]
fn a_node_without_a_device_or_with_two_is_not_joined_and_not_reported() {
    let state = desired(
        vec![node("gate", ExitNode::Offered, &[])],
        StackState::Active,
    );
    let advertised = reach(ExitNode::Offered, &[]);
    let none = reach(ExitNode::Declined, &[]);
    let twice = vec![
        standing("gate", advertised.clone(), none.clone()),
        standing("gate", advertised, none),
    ];
    assert_eq!(
        found(Ledger::new(Vec::new()), &state),
        Vec::<Waiting>::new()
    );
    assert_eq!(found(Ledger::new(twice), &state), Vec::<Waiting>::new());
}

#[test]
fn a_purged_stack_waits_for_nothing() {
    let state = desired(
        vec![node("gate", ExitNode::Offered, &[])],
        StackState::Purged,
    );
    let ledger = Ledger::new(vec![standing(
        "gate",
        reach(ExitNode::Offered, &[]),
        reach(ExitNode::Declined, &[]),
    )]);
    assert_eq!(found(ledger, &state), Vec::<Waiting>::new());
}

#[test]
fn a_tailnet_that_cannot_be_read_is_an_error() {
    let state = desired(
        vec![node("gate", ExitNode::Offered, &[])],
        StackState::Active,
    );
    let approvals = Approvals::new(Memory(Err(TailnetError::InsecureBase)));
    assert!(block_on(approvals.waiting(&state)).is_err());
}

#[test]
fn nothing_is_read_when_no_node_advertises() {
    let state = desired(
        vec![node("web", ExitNode::Declined, &[])],
        StackState::Active,
    );
    let approvals = Approvals::new(Memory(Err(TailnetError::InsecureBase)));
    assert!(block_on(approvals.waiting(&state)).unwrap().is_empty());
}
