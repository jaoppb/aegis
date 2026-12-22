//! Tags of enrolled nodes that differ from git.
//!
//! A node that already has state mints nothing, so changing its effective tags leaves its device as
//! it was. A pass reads the tagged devices once and sets the tags of every node that differs, when
//! both what the device carries and what git declares are tags stack nodes may carry. Git is the
//! truth: a tag changed by hand is set back.

use std::collections::BTreeMap;
use std::future::Future;

use aegis_domain::{
    DesiredState, Host, NodeLabel, Stack, StackKind, StackState, TailnetNode, TailnetTags,
};

use crate::approval::Placement;
use crate::events::{Event, Events, Quiet, TailnetEvent};
use crate::tailnet::{DeviceId, TailnetCause, TailnetError};

/// The tags a device carries, as Tailscale names them. One that is no valid tag is kept, so it is
/// shown and counts as not allowed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarriedTags(Vec<String>);

impl CarriedTags {
    /// Wrap `tags`.
    #[must_use]
    pub const fn new(tags: Vec<String>) -> Self {
        Self(tags)
    }

    /// The tags in order.
    pub fn iter(&self) -> std::slice::Iter<'_, String> {
        self.0.iter()
    }

    /// Whether they are the tags of `declared`, in any order.
    fn matches(&self, declared: &TailnetTags) -> bool {
        let carries = |tag: &str| self.0.iter().any(|each| each == tag);
        self.within(declared) && declared.iter().all(|tag| carries(tag.as_str()))
    }

    /// Whether every one of them is a tag of `allowed`.
    fn within(&self, allowed: &TailnetTags) -> bool {
        let permitted = |tag: &String| allowed.iter().any(|each| each.as_str() == tag);
        self.0.iter().all(permitted)
    }
}

impl<'tags> IntoIterator for &'tags CarriedTags {
    type Item = &'tags String;
    type IntoIter = std::slice::Iter<'tags, String>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A tagged device of a stack node: never one of Aegis itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedDevice {
    identifier: DeviceId,
    hostname: NodeLabel,
    tags: CarriedTags,
}

impl TaggedDevice {
    /// The device `identifier`, called `hostname`, that carries `tags`.
    #[must_use]
    pub const fn new(identifier: DeviceId, hostname: NodeLabel, tags: CarriedTags) -> Self {
        Self {
            identifier,
            hostname,
            tags,
        }
    }
}

/// The tagged devices of stack nodes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaggedDevices(Vec<TaggedDevice>);

impl TaggedDevices {
    /// Wrap `devices`.
    #[must_use]
    pub const fn new(devices: Vec<TaggedDevice>) -> Self {
        Self(devices)
    }

    /// The one device called `hostname`; none when no device or several have that name.
    fn only(&self, hostname: &NodeLabel) -> Option<&TaggedDevice> {
        let mut named = self.0.iter().filter(|each| &each.hostname == hostname);
        let first = named.next();
        named.next().map_or(first, |_| None)
    }
}

/// The Tailscale API: which tags the devices of stack nodes carry, and how to set them.
pub trait DeviceTagging {
    /// Every tagged device that is a stack node's.
    ///
    /// # Errors
    ///
    /// Returns a [`TailnetError`] when Tailscale refuses or cannot be reached.
    fn tagged_devices(&self) -> impl Future<Output = Result<TaggedDevices, TailnetError>> + Send;

    /// Make `tags` the tags of `device`, replacing what it carries.
    ///
    /// # Errors
    ///
    /// Returns a [`TailnetError`] when Tailscale refuses (for example the OAuth client does not own
    /// a tag) or cannot be reached.
    fn set_tags(
        &self,
        device: &DeviceId,
        tags: &TailnetTags,
    ) -> impl Future<Output = Result<(), TailnetError>> + Send;
}

/// Why a node is left with other tags than git declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagFault {
    /// The device or git has a tag stack nodes may not carry, so nothing was written.
    NotAllowed,
    /// Tailscale refused the write or could not be reached; the next pass tries again.
    NotApplied(TailnetCause),
}

/// What git declares and what the device carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagChange {
    declared: TailnetTags,
    carried: CarriedTags,
}

/// A node whose device a pass left with other tags than git declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagDrift {
    place: Placement,
    node: NodeLabel,
    change: TagChange,
    fault: TagFault,
}

impl TagDrift {
    /// The host.
    #[must_use]
    pub const fn host(&self) -> &aegis_domain::HostName {
        self.place.host()
    }

    /// The stack.
    #[must_use]
    pub const fn stack(&self) -> &aegis_domain::StackName {
        self.place.stack()
    }

    /// The node.
    #[must_use]
    pub const fn node(&self) -> &NodeLabel {
        &self.node
    }

    /// The tags git declares.
    #[must_use]
    pub const fn declared(&self) -> &TailnetTags {
        &self.change.declared
    }

    /// The tags the device carries.
    #[must_use]
    pub const fn carried(&self) -> &CarriedTags {
        &self.change.carried
    }

    /// Why it was left.
    #[must_use]
    pub const fn fault(&self) -> TagFault {
        self.fault
    }
}

/// The nodes a pass left drifted, in node order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagDrifts(Vec<TagDrift>);

impl TagDrifts {
    /// The nodes in order.
    pub fn iter(&self) -> std::slice::Iter<'_, TagDrift> {
        self.0.iter()
    }
}

impl<'drifts> IntoIterator for &'drifts TagDrifts {
    type Item = &'drifts TagDrift;
    type IntoIter = std::slice::Iter<'drifts, TagDrift>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A node of an active stack, its place and the tags git declares for it.
#[derive(Clone, Copy)]
struct Declaration<'state> {
    host: &'state Host,
    stack: &'state Stack,
    node: &'state TailnetNode,
}

impl<'state> Declaration<'state> {
    const fn tags(self) -> &'state TailnetTags {
        self.stack.policy().effective_tags(self.node)
    }

    fn drift(self, carried: &CarriedTags, fault: TagFault) -> TagDrift {
        TagDrift {
            place: self.place(),
            node: self.node.hostname().clone(),
            change: TagChange {
                declared: self.tags().clone(),
                carried: carried.clone(),
            },
            fault,
        }
    }

    fn place(self) -> Placement {
        Placement::new(self.host.name().clone(), self.stack.name().clone())
    }

    fn retagged(self) -> Event {
        Event::Tailnet(TailnetEvent::Retagged {
            host: self.host.name().clone(),
            stack: self.stack.name().clone(),
            node: self.node.hostname().clone(),
        })
    }

    fn same_tags(self, other: Self) -> bool {
        within(self.tags(), other.tags()) && within(other.tags(), self.tags())
    }
}

/// Whether every tag of `these` is one of `those`.
fn within(tags: &TailnetTags, ceiling: &TailnetTags) -> bool {
    tags.iter()
        .all(|tag| ceiling.iter().any(|each| each == tag))
}

fn is_active(stack: &Stack) -> bool {
    stack.kind() == StackKind::Host && stack.policy().state() == StackState::Active
}

fn declarations_in<'state>(
    host: &'state Host,
    stack: &'state Stack,
) -> impl Iterator<Item = Declaration<'state>> {
    let nodes = stack.policy().nodes().iter();
    nodes.map(move |node| Declaration { host, stack, node })
}

fn declarations_of(host: &Host) -> impl Iterator<Item = Declaration<'_>> {
    let active = host.stacks().iter().filter(|stack| is_active(stack));
    active.flat_map(move |stack| declarations_in(host, stack))
}

/// One declaration for each hostname. A hostname several nodes declare with different tags is left
/// out: one device answers to it, and no tags would satisfy them all.
fn wanted(state: &DesiredState) -> Vec<Declaration<'_>> {
    let mut named: BTreeMap<&NodeLabel, Vec<Declaration<'_>>> = BTreeMap::new();
    let all = state.hosts().iter().flat_map(declarations_of);
    all.for_each(|each| named.entry(each.node.hostname()).or_default().push(each));
    named
        .into_values()
        .filter_map(|each| agreed(&each))
        .collect()
}

fn agreed<'state>(named: &[Declaration<'state>]) -> Option<Declaration<'state>> {
    let first = *named.first()?;
    let agree = named.iter().all(|each| first.same_tags(*each));
    agree.then_some(first)
}

/// Sets the tags of the devices whose tags differ from git.
#[derive(Debug)]
pub struct Tagging<Api, Sink = Quiet> {
    api: Api,
    allowed: TailnetTags,
    events: Sink,
}

impl<Api> Tagging<Api> {
    /// Sets tags through `api`, and only the tags of `allowed`.
    #[must_use]
    pub const fn new(api: Api, allowed: TailnetTags) -> Self {
        Self {
            api,
            allowed,
            events: Quiet,
        }
    }

    /// The same pass that reports each device it retags to `events`.
    #[must_use]
    pub fn with_events<Sink: Events>(self, events: Sink) -> Tagging<Api, Sink> {
        Tagging {
            api: self.api,
            allowed: self.allowed,
            events,
        }
    }
}

impl<Api: DeviceTagging + Sync, Sink: Events + Sync> Tagging<Api, Sink> {
    /// Retag the device of every node of an active stack of `state` whose tags differ, and answer
    /// the nodes left drifted. A node whose device is missing or ambiguous is not joined yet and is
    /// left out. Nothing is read when `state` declares no node.
    ///
    /// # Errors
    ///
    /// Returns a [`TailnetError`] when the devices cannot be read.
    pub async fn converge(&self, state: &DesiredState) -> Result<TagDrifts, TailnetError> {
        let nodes = wanted(state);
        let devices = read_for(&self.api, &nodes).await?;
        Ok(settle_all(self, nodes, &devices).await)
    }

    fn permits(&self, node: Declaration<'_>, carried: &CarriedTags) -> bool {
        within(node.tags(), &self.allowed) && carried.within(&self.allowed)
    }

    async fn retag(&self, node: Declaration<'_>, device: &TaggedDevice) -> Option<TagDrift> {
        let written = self.api.set_tags(&device.identifier, node.tags()).await;
        let failed = written.map(|()| self.events.record(&node.retagged()));
        let error = failed.err()?;
        Some(node.drift(&device.tags, TagFault::NotApplied(error.cause())))
    }
}

/// The devices of `api`, read only when some node is declared.
async fn read_for<Api: DeviceTagging + Sync>(
    api: &Api,
    nodes: &[Declaration<'_>],
) -> Result<TaggedDevices, TailnetError> {
    if nodes.is_empty() {
        return Ok(TaggedDevices::default());
    }
    api.tagged_devices().await
}

async fn settle_all<Api: DeviceTagging + Sync, Sink: Events + Sync>(
    tagging: &Tagging<Api, Sink>,
    nodes: Vec<Declaration<'_>>,
    devices: &TaggedDevices,
) -> TagDrifts {
    let mut left = Vec::new();
    for node in nodes {
        left.extend(settle(tagging, node, devices).await);
    }
    TagDrifts(left)
}

/// Retag the device of `node` when its tags differ, and answer the node when it stays drifted.
async fn settle<Api: DeviceTagging + Sync, Sink: Events + Sync>(
    tagging: &Tagging<Api, Sink>,
    node: Declaration<'_>,
    devices: &TaggedDevices,
) -> Option<TagDrift> {
    let device = devices.only(node.node.hostname())?;
    if device.tags.matches(node.tags()) {
        return None;
    }
    if !tagging.permits(node, &device.tags) {
        return Some(node.drift(&device.tags, TagFault::NotAllowed));
    }
    tagging.retag(node, device).await
}
