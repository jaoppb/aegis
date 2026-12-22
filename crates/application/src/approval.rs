//! Routes and exit nodes that a node advertises and the tailnet has not approved.
//!
//! A node only asks the tailnet to use what it advertises: Tailscale uses it once the policy
//! (`autoApprovers`) or an admin approves it. This reads what each device advertises and what is
//! approved, and names the nodes of the repository that wait.

use std::future::Future;

use aegis_domain::{
    Cidr, Cidrs, DesiredState, ExitNode, Host, HostName, NodeLabel, Stack, StackKind, StackName,
    StackState, TailnetNode,
};

use crate::tailnet::TailnetError;

/// What a node waits to have approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Approval {
    /// Subnet routes.
    Routes,
    /// The exit node.
    ExitNode,
}

/// What a device advertises, or what the tailnet approved of it: an exit node and networks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reach {
    exit: ExitNode,
    networks: Cidrs,
}

impl Reach {
    /// An exit node as `exit` says, and `networks`.
    #[must_use]
    pub const fn new(exit: ExitNode, networks: Cidrs) -> Self {
        Self { exit, networks }
    }

    fn reaches(&self, network: &Cidr) -> bool {
        self.networks.iter().any(|each| each == network)
    }

    const fn is_exit(&self) -> bool {
        matches!(self.exit, ExitNode::Offered)
    }
}

/// A device of the tailnet: its hostname, what it advertises and what is approved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    hostname: NodeLabel,
    advertised: Reach,
    approved: Reach,
}

impl Standing {
    /// The device `hostname` advertises `advertised`, of which `approved` is approved.
    #[must_use]
    pub const fn new(hostname: NodeLabel, advertised: Reach, approved: Reach) -> Self {
        Self {
            hostname,
            advertised,
            approved,
        }
    }

    /// Whether a declared network is advertised and not approved.
    fn routes_wait(&self, node: &TailnetNode) -> bool {
        let waiting =
            |network: &&Cidr| self.advertised.reaches(network) && !self.approved.reaches(network);
        node.advertised_routes().iter().filter(waiting).count() > 0
    }

    /// Whether the exit node is declared and advertised and not approved.
    const fn exit_waits(&self, node: &TailnetNode) -> bool {
        let declared = matches!(node.exit_node(), ExitNode::Offered);
        declared && self.advertised.is_exit() && !self.approved.is_exit()
    }
}

/// The devices of the tailnet that advertise something.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ledger(Vec<Standing>);

impl Ledger {
    /// Wrap `standings`.
    #[must_use]
    pub const fn new(standings: Vec<Standing>) -> Self {
        Self(standings)
    }

    /// The one device called `hostname`; none when no device or several have that name.
    fn only(&self, hostname: &NodeLabel) -> Option<&Standing> {
        let mut named = self.0.iter().filter(|each| &each.hostname == hostname);
        let first = named.next();
        named.next().map_or(first, |_| None)
    }
}

/// The Tailscale API: what each device advertises and what is approved.
pub trait RouteLedger {
    /// Every device that advertises routes or an exit node.
    ///
    /// # Errors
    ///
    /// Returns a [`TailnetError`] when Tailscale refuses (for example the OAuth client lacks the
    /// scope) or cannot be reached.
    fn ledger(&self) -> impl Future<Output = Result<Ledger, TailnetError>> + Send;
}

/// The host and the stack a node belongs to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Placement {
    host: HostName,
    stack: StackName,
}

impl Placement {
    /// The `stack` that runs on `host`.
    #[must_use]
    pub const fn new(host: HostName, stack: StackName) -> Self {
        Self { host, stack }
    }

    /// The host.
    #[must_use]
    pub const fn host(&self) -> &HostName {
        &self.host
    }

    /// The stack.
    #[must_use]
    pub const fn stack(&self) -> &StackName {
        &self.stack
    }
}

/// A node of a stack that waits for an approval.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Waiting {
    place: Placement,
    node: NodeLabel,
    kind: Approval,
}

impl Waiting {
    /// The `node` at `place` waits for `kind` to be approved.
    #[must_use]
    pub const fn new(place: Placement, node: NodeLabel, kind: Approval) -> Self {
        Self { place, node, kind }
    }

    /// The host.
    #[must_use]
    pub const fn host(&self) -> &HostName {
        &self.place.host
    }

    /// The stack.
    #[must_use]
    pub const fn stack(&self) -> &StackName {
        &self.place.stack
    }

    /// The node.
    #[must_use]
    pub const fn node(&self) -> &NodeLabel {
        &self.node
    }

    /// What waits.
    #[must_use]
    pub const fn kind(&self) -> Approval {
        self.kind
    }
}

/// The nodes that wait for an approval, in host, stack and node order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Waitings(Vec<Waiting>);

impl Waitings {
    /// Wrap `waiting`, keeping its order.
    #[must_use]
    pub const fn new(waiting: Vec<Waiting>) -> Self {
        Self(waiting)
    }

    /// The waiting nodes in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Waiting> {
        self.0.iter()
    }

    /// The number of waiting nodes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether nothing waits.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'waiting> IntoIterator for &'waiting Waitings {
    type Item = &'waiting Waiting;
    type IntoIter = std::slice::Iter<'waiting, Waiting>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A node of a stack and the stack's place.
#[derive(Clone, Copy)]
struct Advertiser<'state> {
    host: &'state Host,
    stack: &'state Stack,
    node: &'state TailnetNode,
}

impl Advertiser<'_> {
    fn waiting(self, kind: Approval) -> Waiting {
        let place = Placement::new(self.host.name().clone(), self.stack.name().clone());
        Waiting::new(place, self.node.hostname().clone(), kind)
    }
}

fn is_active(stack: &Stack) -> bool {
    stack.kind() == StackKind::Host && stack.policy().state() == StackState::Active
}

fn advertisers_in<'state>(
    host: &'state Host,
    stack: &'state Stack,
) -> impl Iterator<Item = Advertiser<'state>> {
    let nodes = stack.policy().nodes().iter();
    let advertising = nodes.filter(|node| node.advertises());
    advertising.map(move |node| Advertiser { host, stack, node })
}

fn advertisers_of(host: &Host) -> impl Iterator<Item = Advertiser<'_>> {
    let active = host.stacks().iter().filter(|stack| is_active(stack));
    active.flat_map(move |stack| advertisers_in(host, stack))
}

fn advertisers(state: &DesiredState) -> Vec<Advertiser<'_>> {
    state.hosts().iter().flat_map(advertisers_of).collect()
}

/// Reads the approval state of the advertised routes and exit nodes of a desired state.
#[derive(Debug)]
pub struct Approvals<Source> {
    source: Source,
}

impl<Source> Approvals<Source> {
    /// Reads the tailnet through `source`.
    #[must_use]
    pub const fn new(source: Source) -> Self {
        Self { source }
    }
}

impl<Source: RouteLedger + Sync> Approvals<Source> {
    /// The nodes of `state` that advertise routes or an exit node the tailnet has not approved. A
    /// node whose device is missing or ambiguous is not joined yet and is left out.
    ///
    /// # Errors
    ///
    /// Returns a [`TailnetError`] when the tailnet cannot be read.
    pub async fn waiting(&self, state: &DesiredState) -> Result<Waitings, TailnetError> {
        let nodes = advertisers(state);
        let ledger = read_for(&self.source, &nodes).await?;
        Ok(waiting_among(nodes, &ledger))
    }
}

/// The ledger of `source`, read only when some node advertises.
async fn read_for<Source: RouteLedger + Sync>(
    source: &Source,
    nodes: &[Advertiser<'_>],
) -> Result<Ledger, TailnetError> {
    if nodes.is_empty() {
        return Ok(Ledger::default());
    }
    source.ledger().await
}

fn waiting_at(advertiser: Advertiser<'_>, ledger: &Ledger) -> Vec<Waiting> {
    let Some(standing) = ledger.only(advertiser.node.hostname()) else {
        return Vec::new();
    };
    let routes = standing.routes_wait(advertiser.node);
    let exit = standing.exit_waits(advertiser.node);
    let routes = routes.then(|| advertiser.waiting(Approval::Routes));
    let exit = exit.then(|| advertiser.waiting(Approval::ExitNode));
    routes.into_iter().chain(exit).collect()
}

fn waiting_among(nodes: Vec<Advertiser<'_>>, ledger: &Ledger) -> Waitings {
    let found = nodes.into_iter().flat_map(|each| waiting_at(each, ledger));
    Waitings::new(found.collect())
}
