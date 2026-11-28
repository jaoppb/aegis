//! Whether a request an agent makes for a tailnet node matches what the desired state says its
//! host runs.

use std::fmt;
use std::num::NonZeroU32;

use aegis_domain::{
    DesiredState, HostName, NodeLabel, Stack, StackName, StackPolicy, StackState, TailnetNode,
    TailnetTags, exposed_nodes,
};

use crate::enroll::EnrollmentRequest;
use crate::outcome::Outcome;

/// A request does not match the desired state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Misplaced {
    /// The stack is not an active stack of the host that declares a node with that hostname.
    NotPlaced,
    /// The tags asked for are not exactly the tags of the node.
    WrongTags,
}

impl fmt::Display for Misplaced {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPlaced => formatter
                .write_str("the desired state does not place a node of that name on this host"),
            Self::WrongTags => formatter.write_str("the tags are not the tags of the node"),
        }
    }
}

impl std::error::Error for Misplaced {}

fn same_tags(asked: &TailnetTags, declared: &TailnetTags) -> bool {
    let within = |tags: &TailnetTags, other: &TailnetTags| {
        tags.iter()
            .all(|tag| other.iter().any(|candidate| candidate == tag))
    };
    within(asked, declared) && within(declared, asked)
}

fn declared<'policy>(
    policy: &'policy StackPolicy,
    node: &NodeLabel,
) -> Option<&'policy TailnetNode> {
    policy.nodes().iter().find(|found| found.hostname() == node)
}

/// The stack of `host` named `stack`, when the desired state has one.
fn stack_of<'state>(
    state: &'state DesiredState,
    host: &HostName,
    stack: &StackName,
) -> Option<&'state Stack> {
    let own = state.hosts().iter().find(|found| found.name() == host)?;
    own.stacks().iter().find(|found| found.name() == stack)
}

/// How many tailnet nodes the stack `stack` of `host` declares, at least one.
#[must_use]
pub fn node_count(state: &DesiredState, host: &HostName, stack: &StackName) -> NonZeroU32 {
    let found = stack_of(state, host, stack);
    let count = found.map_or(0, |known| known.policy().nodes().len());
    let count = u32::try_from(count).unwrap_or(u32::MAX);
    NonZeroU32::new(count).unwrap_or(NonZeroU32::MIN)
}

/// Whether the desired state has a stack of `host` named `stack`, whatever its state.
#[must_use]
pub fn knows_stack(state: &DesiredState, host: &HostName, stack: &StackName) -> bool {
    stack_of(state, host, stack).is_some()
}

/// Check `request` of the agent of `host` against the desired state.
///
/// The stack must exist under `host`, be active, declare a node named like the hostname and carry
/// exactly the tags asked for, the node's own or else the stack's.
///
/// # Errors
///
/// Returns [`Misplaced::NotPlaced`] when the stack is missing, purged or declares no such node,
/// and [`Misplaced::WrongTags`] when its tags differ.
pub fn check_enrollment(
    state: &DesiredState,
    host: &HostName,
    request: &EnrollmentRequest,
) -> Result<(), Misplaced> {
    let found = stack_of(state, host, request.stack()).ok_or(Misplaced::NotPlaced)?;
    let policy = found.policy();
    let active = policy.state() == StackState::Active;
    let node = declared(policy, request.node())
        .filter(|_| active)
        .ok_or(Misplaced::NotPlaced)?;
    same_tags(request.tags(), policy.effective_tags(node))
        .then_some(())
        .ok_or(Misplaced::WrongTags)
}

/// Whether the tailnet node `node` must stay: a stack that is not purged declares the hostname, on
/// any host or in the reserved `aegis/` directory, or a stack is rejected and may still run with
/// it. Node names are shared by the whole tailnet, so the node is then someone's, and deleting it
/// would break the owner. The agent and the controller both ask this.
#[must_use]
pub(crate) fn node_is_held(outcome: &Outcome, node: &NodeLabel) -> bool {
    let state = outcome.state();
    let hosted = state.hosts().iter().flat_map(|found| found.stacks().iter());
    let live = hosted
        .chain(state.reserved().iter())
        .filter(|stack| stack.policy().state() == StackState::Active);
    let claimed = live.flat_map(exposed_nodes).any(|name| name == *node);
    claimed || !outcome.rejected().is_empty()
}

/// Whether the agent of `host` may delete the node `node`.
///
/// A stack of `host` must be marked purged with a node of that hostname, and the
/// node must not be held by another stack or by a rejected one ([`node_is_held`], the agent's own
/// rule).
#[must_use]
pub fn purges_node(outcome: &Outcome, host: &HostName, node: &NodeLabel) -> bool {
    let hosts = outcome.state().hosts();
    let own = hosts.iter().find(|found| found.name() == host);
    let owns_node = |stack: &Stack| {
        let named = exposed_nodes(stack).iter().any(|name| name == node);
        named && stack.policy().state() == StackState::Purged
    };
    let tombstoned = own.is_some_and(|found| found.stacks().iter().any(owns_node));
    tombstoned && !node_is_held(outcome, node)
}
