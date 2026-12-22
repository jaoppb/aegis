//! Retagging the devices of the nodes whose tags differ from git, through an in-memory tailnet.

use std::future::{Future, ready};
use std::sync::Mutex;

use aegis_application::{
    CarriedTags, DeviceId, DeviceTagging, Event, Events, TagDrift, TagFault, TaggedDevice,
    TaggedDevices, Tagging, TailnetCause, TailnetError, TailnetEvent,
};
use aegis_domain::{
    ComposeSource, ComposeSummary, DesiredState, Host, HostName, Hosts, NodeLabel, Services, Stack,
    StackDefinition, StackIdentity, StackKind, StackName, StackPolicy, StackState, Stacks,
    TailnetNode, TailnetNodes, TailnetTags, Volumes,
};

/// What the fake tailnet holds, and the retag calls it took.
struct Memory {
    devices: Result<Vec<TaggedDevice>, TailnetError>,
    refusing: Option<TailnetCause>,
    retagged: Mutex<Vec<String>>,
}

#[cfg(test)]
impl Memory {
    fn new(devices: Vec<TaggedDevice>) -> Self {
        Self {
            devices: Ok(devices),
            refusing: None,
            retagged: Mutex::default(),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.retagged.lock().unwrap().clone()
    }
}

#[cfg(test)]
impl DeviceTagging for &Memory {
    fn tagged_devices(&self) -> impl Future<Output = Result<TaggedDevices, TailnetError>> + Send {
        ready(self.devices.clone().map(TaggedDevices::new))
    }

    fn set_tags(
        &self,
        device: &DeviceId,
        tags: &TailnetTags,
    ) -> impl Future<Output = Result<(), TailnetError>> + Send {
        let call = format!("{device} {}", tags.join());
        self.retagged.lock().unwrap().push(call);
        let refused = self.refusing.map(TailnetError::Refused);
        ready(refused.map_or(Ok(()), Err))
    }
}

/// The events a pass recorded.
#[derive(Default)]
struct Heard(Mutex<Vec<Event>>);

#[cfg(test)]
impl Events for Heard {
    fn record(&self, event: &Event) {
        self.0.lock().unwrap().push(event.clone());
    }
}

#[cfg(test)]
fn tags(names: &str) -> TailnetTags {
    TailnetTags::parse_list(names).unwrap()
}

#[cfg(test)]
fn device(identifier: &str, hostname: &str, carried: &[&str]) -> TaggedDevice {
    let carried = carried.iter().map(ToString::to_string).collect();
    TaggedDevice::new(
        DeviceId::new(identifier).unwrap(),
        NodeLabel::new(hostname).unwrap(),
        CarriedTags::new(carried),
    )
}

#[cfg(test)]
fn stack(name: &str, nodes: Vec<TailnetNode>, names: &str) -> Stack {
    let policy = StackPolicy::new(TailnetNodes::new(nodes), tags(names), StackState::Active);
    named(name, policy)
}

#[cfg(test)]
fn named(name: &str, policy: StackPolicy) -> Stack {
    let compose = ComposeSummary::new(Services::default(), Volumes::default());
    let definition = StackDefinition::new(policy, ComposeSource::new("x"), compose);
    let identity = StackIdentity::new(StackName::new(name).unwrap(), StackKind::Host);
    Stack::new(identity, definition)
}

#[cfg(test)]
fn node(name: &str) -> TailnetNode {
    TailnetNode::new(NodeLabel::new(name).unwrap())
}

#[cfg(test)]
fn desired(stacks: Vec<Stack>) -> DesiredState {
    let host = Host::new(HostName::new("box").unwrap(), Stacks::new(stacks));
    DesiredState::new(Hosts::new(vec![host]), Stacks::default())
}

/// One node `web` of an active stack that declares `names`.
#[cfg(test)]
fn web(names: &str) -> DesiredState {
    desired(vec![stack("web", vec![node("web")], names)])
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

/// The drift left after a pass over `state` with `allowed` as the ceiling.
#[cfg(test)]
fn left(tailnet: &Memory, allowed: &str, state: &DesiredState) -> Vec<TagDrift> {
    let tagging = Tagging::new(tailnet, tags(allowed));
    let pass = block_on(tagging.converge(state)).unwrap();
    pass.iter().cloned().collect()
}

#[cfg(test)]
const ALLOWED: &str = "tag:web,tag:app,tag:vault";

#[test]
fn a_node_whose_device_carries_other_allowed_tags_is_retagged_to_its_effective_tags() {
    let tailnet = Memory::new(vec![device("7", "web", &["tag:web"])]);
    let drift = left(&tailnet, ALLOWED, &web("tag:web,tag:vault"));
    assert_eq!(drift, []);
    assert_eq!(tailnet.calls(), ["7 tag:web,tag:vault"]);
}

#[test]
fn a_retag_is_recorded_with_its_host_stack_and_node() {
    let tailnet = Memory::new(vec![device("7", "web", &["tag:web"])]);
    let heard = Heard::default();
    let tagging = Tagging::new(&tailnet, tags(ALLOWED)).with_events(&heard);
    block_on(tagging.converge(&web("tag:app"))).unwrap();
    let expected = Event::Tailnet(TailnetEvent::Retagged {
        host: HostName::new("box").unwrap(),
        stack: StackName::new("web").unwrap(),
        node: NodeLabel::new("web").unwrap(),
    });
    assert_eq!(*heard.0.lock().unwrap(), [expected]);
}

#[test]
fn a_node_with_tags_of_its_own_is_compared_with_those_and_not_the_stacks() {
    let own = node("web").with_tags(tags("tag:vault"));
    let state = desired(vec![stack("web", vec![own], "tag:app")]);
    let tailnet = Memory::new(vec![device("7", "web", &["tag:app"])]);
    assert_eq!(left(&tailnet, ALLOWED, &state), []);
    assert_eq!(tailnet.calls(), ["7 tag:vault"]);
}

#[test]
fn equal_tags_in_another_order_write_nothing() {
    let tailnet = Memory::new(vec![device("7", "web", &["tag:vault", "tag:web"])]);
    assert_eq!(left(&tailnet, ALLOWED, &web("tag:web,tag:vault")), []);
    assert_eq!(tailnet.calls(), Vec::<String>::new());
}

#[test]
fn a_device_tag_outside_the_ceiling_writes_nothing_and_is_not_allowed() {
    for outside in ["tag:admin", "not-a-tag"] {
        let tailnet = Memory::new(vec![device("7", "web", &[outside])]);
        let drift = left(&tailnet, ALLOWED, &web("tag:app"));
        assert_eq!(drift.len(), 1);
        assert_eq!(drift[0].fault(), TagFault::NotAllowed);
        assert_eq!(tailnet.calls(), Vec::<String>::new());
    }
}

#[test]
fn an_effective_tag_outside_the_ceiling_writes_nothing_and_is_not_allowed() {
    let tailnet = Memory::new(vec![device("7", "web", &["tag:app"])]);
    let drift = left(&tailnet, ALLOWED, &web("tag:admin"));
    assert_eq!(drift.len(), 1);
    assert_eq!(drift[0].fault(), TagFault::NotAllowed);
    assert_eq!(tailnet.calls(), Vec::<String>::new());
}

#[test]
fn a_drifted_node_names_its_place_and_both_tag_lists() {
    let tailnet = Memory::new(vec![device("7", "web", &["tag:app"])]);
    let drift = left(&tailnet, ALLOWED, &web("tag:admin"));
    assert_eq!(drift[0].node().as_str(), "web");
    assert_eq!(drift[0].host().as_str(), "box");
    assert_eq!(drift[0].stack().as_str(), "web");
    assert_eq!(drift[0].declared(), &tags("tag:admin"));
    assert_eq!(drift[0].carried().iter().collect::<Vec<_>>(), ["tag:app"]);
}

#[test]
fn a_refused_write_reports_the_tags_as_not_applied() {
    let mut tailnet = Memory::new(vec![device("7", "web", &["tag:web"])]);
    tailnet.refusing = Some(TailnetCause::TagDenied);
    let drift = left(&tailnet, ALLOWED, &web("tag:app"));
    assert_eq!(drift.len(), 1);
    assert_eq!(
        drift[0].fault(),
        TagFault::NotApplied(TailnetCause::TagDenied)
    );
}

#[test]
fn a_missing_or_ambiguous_device_is_skipped() {
    let none = Memory::new(Vec::new());
    assert_eq!(left(&none, ALLOWED, &web("tag:app")), []);
    let twice = Memory::new(vec![
        device("7", "web", &["tag:web"]),
        device("8", "web", &["tag:web"]),
    ]);
    assert_eq!(left(&twice, ALLOWED, &web("tag:app")), []);
    assert_eq!(twice.calls(), Vec::<String>::new());
}

#[test]
fn a_hostname_declared_with_different_tags_is_skipped() {
    let state = desired(vec![
        stack("one", vec![node("web")], "tag:app"),
        stack("two", vec![node("web")], "tag:vault"),
    ]);
    let tailnet = Memory::new(vec![device("7", "web", &["tag:web"])]);
    assert_eq!(left(&tailnet, ALLOWED, &state), []);
    assert_eq!(tailnet.calls(), Vec::<String>::new());
}

#[test]
fn a_hostname_declared_twice_with_equal_tags_is_retagged_once() {
    let state = desired(vec![
        stack("one", vec![node("web")], "tag:app"),
        stack("two", vec![node("web")], "tag:app"),
    ]);
    let tailnet = Memory::new(vec![device("7", "web", &["tag:web"])]);
    assert_eq!(left(&tailnet, ALLOWED, &state), []);
    assert_eq!(tailnet.calls(), ["7 tag:app"]);
}

#[test]
fn a_purged_stack_is_skipped() {
    let nodes = TailnetNodes::new(vec![node("web")]);
    let policy = StackPolicy::new(nodes, tags("tag:app"), StackState::Purged);
    let state = desired(vec![named("web", policy)]);
    let tailnet = Memory::new(vec![device("7", "web", &["tag:web"])]);
    assert_eq!(left(&tailnet, ALLOWED, &state), []);
    assert_eq!(tailnet.calls(), Vec::<String>::new());
}

#[test]
fn a_tailnet_that_cannot_be_read_is_an_error() {
    let mut tailnet = Memory::new(Vec::new());
    tailnet.devices = Err(TailnetError::InsecureBase);
    let tagging = Tagging::new(&tailnet, tags(ALLOWED));
    assert!(block_on(tagging.converge(&web("tag:app"))).is_err());
}

#[test]
fn nothing_is_read_when_the_desired_state_has_no_node() {
    let mut tailnet = Memory::new(Vec::new());
    tailnet.devices = Err(TailnetError::InsecureBase);
    let state = desired(vec![stack("web", Vec::new(), "")]);
    assert_eq!(left(&tailnet, ALLOWED, &state), []);
}
