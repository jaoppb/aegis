//! The JSON and form bodies of the Tailscale API.

use aegis_application::{
    CarriedTags, DeviceId, Ledger, Reach, Standing, TaggedDevice, TaggedDevices,
};
use aegis_domain::{
    AegisRole, Cidr, Cidrs, ExitNode, NodeLabel, TailnetName, TailnetTag, TailnetTags,
};
use serde::{Deserialize, Serialize};

/// How long a minted key stays valid. It is single-use, so this only bounds an unused key.
const KEY_LIFETIME_SECONDS: u64 = 3600;

/// The answer of the token endpoint.
#[derive(Deserialize)]
pub(super) struct TokenReply {
    access_token: String,
}

impl TokenReply {
    pub(super) fn into_token(self) -> String {
        self.access_token
    }
}

/// The body Tailscale answers a refused request with. Only its `message` is read.
#[derive(Deserialize)]
pub(super) struct ErrorReply {
    message: String,
}

impl ErrorReply {
    /// The message, unless it is empty.
    pub(super) fn into_message(self) -> Option<String> {
        (!self.message.is_empty()).then_some(self.message)
    }
}

/// A flag of a key request, written as a JSON boolean.
#[derive(Clone, Copy)]
enum Switch {
    Enabled,
    Disabled,
}

impl Serialize for Switch {
    fn serialize<Out: serde::Serializer>(&self, out: Out) -> Result<Out::Ok, Out::Error> {
        out.serialize_bool(matches!(self, Self::Enabled))
    }
}

/// The body of a key request: one single-use, pre-authorized, non-ephemeral, tagged key.
#[derive(Serialize)]
pub(super) struct KeyRequest {
    capabilities: Capabilities,
    #[serde(rename = "expirySeconds")]
    expiry_seconds: u64,
}

#[derive(Serialize)]
struct Capabilities {
    devices: Devices,
}

#[derive(Serialize)]
struct Devices {
    create: Create,
}

#[derive(Serialize)]
struct Create {
    reusable: Switch,
    ephemeral: Switch,
    preauthorized: Switch,
    tags: Vec<String>,
}

impl KeyRequest {
    /// The request for a key that tags its node with `tags`.
    pub(super) fn single_use(tags: &TailnetTags) -> Self {
        let create = Create {
            reusable: Switch::Disabled,
            ephemeral: Switch::Disabled,
            preauthorized: Switch::Enabled,
            tags: tags.iter().map(ToString::to_string).collect(),
        };
        Self {
            capabilities: Capabilities {
                devices: Devices { create },
            },
            expiry_seconds: KEY_LIFETIME_SECONDS,
        }
    }
}

/// The answer of the key endpoint.
#[derive(Deserialize)]
pub(super) struct KeyReply {
    key: String,
}

impl KeyReply {
    pub(super) fn into_key(self) -> String {
        self.key
    }
}

/// The answer of the device list endpoint.
#[derive(Deserialize)]
pub(super) struct DeviceList {
    devices: Vec<Device>,
}

#[derive(Deserialize)]
struct Device {
    #[serde(rename = "id")]
    identifier: String,
    #[serde(flatten)]
    names: DeviceNames,
    tags: Option<Vec<String>>,
    #[serde(flatten)]
    routes: DeviceRoutes,
}

/// What a device is called.
#[derive(Deserialize)]
struct DeviceNames {
    hostname: Option<String>,
    /// The device's full `MagicDNS` name, such as `app.taildfab0.ts.net`.
    name: Option<String>,
}

/// The routes a device advertises and the ones the tailnet approved.
#[derive(Deserialize)]
struct DeviceRoutes {
    #[serde(default, rename = "advertisedRoutes")]
    advertised: Vec<String>,
    #[serde(default, rename = "enabledRoutes")]
    enabled: Vec<String>,
}

fn is_role_tag(tag: &str) -> bool {
    TailnetTag::new(tag).is_ok_and(|valid| AegisRole::is_role_tag(&valid))
}

impl Device {
    /// Whether this is a stack's node called `hostname`: only a tagged device qualifies, so a
    /// person's own machine that shares the name is never matched, and neither is a node of Aegis
    /// itself (the controller or an agent). Case is ignored, as in DNS.
    fn is_named(&self, hostname: &str) -> bool {
        let tagged = self.tags.as_ref().is_some_and(|tags| !tags.is_empty());
        let aegis = self.tags.iter().flatten().any(|tag| is_role_tag(tag));
        let found = self.names.hostname.as_deref();
        tagged && !aegis && found.is_some_and(|name| name.eq_ignore_ascii_case(hostname))
    }
}

impl Device {
    /// Whether every tag of the device is one of `allowed`.
    fn carries_only(&self, allowed: &TailnetTags) -> bool {
        let permitted = |tag: &String| allowed.iter().any(|each| each.as_str() == tag);
        self.tags.iter().flatten().all(permitted)
    }
}

/// The suffix every tailnet's `MagicDNS` names end in.
const MAGIC_DNS_ROOT: &str = ".ts.net";

impl Device {
    /// The tailnet in this device's `MagicDNS` name: everything after its first label.
    fn tailnet(&self) -> Option<TailnetName> {
        let full = self
            .names
            .name
            .as_deref()?
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let (_, suffix) = full.split_once('.')?;
        let named = suffix.ends_with(MAGIC_DNS_ROOT);
        named.then(|| TailnetName::new(suffix).ok()).flatten()
    }
}

/// The routes Tailscale writes for an exit node.
const EXIT_ROUTES: [&str; 2] = ["0.0.0.0/0", "::/0"];

/// The exit node and the networks among `routes`; a route that is no network is left out.
fn reach_of(routes: &[String]) -> Reach {
    let exit = routes
        .iter()
        .any(|route| EXIT_ROUTES.contains(&route.as_str()));
    let networks = routes.iter().filter_map(|route| Cidr::new(route).ok());
    let exit = if exit {
        ExitNode::Offered
    } else {
        ExitNode::Declined
    };
    Reach::new(exit, Cidrs::new(networks.collect()))
}

impl Device {
    /// What the device advertises and what is approved, when it is a stack's node.
    fn standing(&self) -> Option<Standing> {
        let hostname = NodeLabel::new(self.names.hostname.as_deref()?).ok()?;
        let named = self.is_named(hostname.as_str());
        let advertised = reach_of(&self.routes.advertised);
        let approved = reach_of(&self.routes.enabled);
        named.then(|| Standing::new(hostname, advertised, approved))
    }
}

impl Device {
    /// The device as a stack node's, when it is one and its id and hostname can be used.
    fn tagged(&self) -> Option<TaggedDevice> {
        let found = self.names.hostname.as_deref()?.to_ascii_lowercase();
        let hostname = NodeLabel::new(found).ok()?;
        let identifier = DeviceId::new(self.identifier.as_str()).ok()?;
        let tags = CarriedTags::new(self.tags.clone().unwrap_or_default());
        let named = self.is_named(hostname.as_str());
        named.then(|| TaggedDevice::new(identifier, hostname, tags))
    }
}

/// The body that replaces the tags of a device.
#[derive(Serialize)]
pub(super) struct TagsRequest {
    tags: Vec<String>,
}

impl TagsRequest {
    pub(super) fn new(tags: &TailnetTags) -> Self {
        Self {
            tags: tags.iter().map(ToString::to_string).collect(),
        }
    }
}

impl DeviceList {
    /// The tagged devices of stack nodes.
    pub(super) fn tagged_devices(&self) -> TaggedDevices {
        TaggedDevices::new(self.devices.iter().filter_map(Device::tagged).collect())
    }

    /// The stack nodes among the devices and what each advertises and has approved.
    pub(super) fn ledger(&self) -> Ledger {
        Ledger::new(self.devices.iter().filter_map(Device::standing).collect())
    }

    /// The tailnet the devices belong to, read from the first device that names it.
    pub(super) fn tailnet(&self) -> Option<TailnetName> {
        self.devices.iter().find_map(Device::tailnet)
    }

    /// The ids of the tagged devices whose hostname is `hostname`.
    pub(super) fn ids_of(&self, hostname: &str) -> Vec<&str> {
        let matching = self
            .devices
            .iter()
            .filter(|device| device.is_named(hostname));
        matching.map(|device| device.identifier.as_str()).collect()
    }

    /// The same, for devices whose tags all lie in `allowed`.
    pub(super) fn ids_of_allowed(&self, hostname: &str, allowed: &TailnetTags) -> Vec<&str> {
        let matching = self
            .devices
            .iter()
            .filter(|device| device.is_named(hostname) && device.carries_only(allowed));
        matching.map(|device| device.identifier.as_str()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(json: &str) -> DeviceList {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_key_request_is_single_use_preauthorized_non_ephemeral_and_expires() {
        let tags: TailnetTags = std::iter::once(TailnetTag::new("tag:app").unwrap()).collect();
        let body = serde_json::to_value(KeyRequest::single_use(&tags)).unwrap();
        let expected = serde_json::json!({
            "capabilities": { "devices": { "create": {
                "reusable": false, "ephemeral": false, "preauthorized": true,
                "tags": ["tag:app"],
            }}},
            "expirySeconds": 3600,
        });
        assert_eq!(body, expected);
    }

    #[test]
    fn hostnames_match_ignoring_case() {
        let devices = list(r#"{"devices":[{"id":"1","hostname":"App","tags":["tag:a"]}]}"#);
        assert_eq!(devices.ids_of("aPP"), ["1"]);
    }

    #[test]
    fn untagged_and_nameless_devices_never_match() {
        let devices = list(
            r#"{"devices":[
                {"id":"1","hostname":"app"},
                {"id":"2","hostname":"app","tags":[]},
                {"id":"3","tags":["tag:a"]}
            ]}"#,
        );
        assert_eq!(devices.ids_of("app"), Vec::<&str>::new());
    }

    #[test]
    fn a_node_outside_the_allowed_tags_never_matches() {
        let devices = list(
            r#"{"devices":[
                {"id":"1","hostname":"app","tags":["tag:server"]},
                {"id":"2","hostname":"app","tags":["tag:app","tag:server"]},
                {"id":"3","hostname":"app","tags":["tag:app"]}
            ]}"#,
        );
        let allowed = TailnetTags::new(vec![TailnetTag::new("tag:app").unwrap()]);
        assert_eq!(devices.ids_of_allowed("app", &allowed), ["3"]);
    }

    #[test]
    fn aegis_nodes_never_match() {
        let devices = list(
            r#"{"devices":[
                {"id":"1","hostname":"app","tags":["tag:aegis-agent"]},
                {"id":"2","hostname":"app","tags":["tag:app","tag:aegis-controller"]}
            ]}"#,
        );
        assert_eq!(devices.ids_of("app"), Vec::<&str>::new());
    }

    #[test]
    fn the_tailnet_is_the_suffix_of_a_device_name() {
        let devices = list(
            r#"{"devices":[
                {"id":"1","hostname":"odd","name":"nodots"},
                {"id":"2","hostname":"app","name":"app.taildfab0.ts.net"}
            ]}"#,
        );
        assert_eq!(devices.tailnet().unwrap().as_str(), "taildfab0.ts.net");
    }

    #[test]
    fn a_name_outside_ts_net_is_not_a_tailnet() {
        let devices = list(r#"{"devices":[{"id":"1","name":"app.example.com"}]}"#);
        assert!(devices.tailnet().is_none());
        assert!(list(r#"{"devices":[]}"#).tailnet().is_none());
    }

    #[test]
    fn the_ledger_splits_the_exit_node_from_the_networks_and_skips_other_devices() {
        let devices = list(
            r#"{"devices":[
                {"id":"1","hostname":"gate","tags":["tag:a"],
                 "advertisedRoutes":["0.0.0.0/0","::/0","10.0.0.0/24"],"enabledRoutes":["10.0.0.0/24"]},
                {"id":"2","hostname":"mine","advertisedRoutes":["10.1.0.0/24"]},
                {"id":"3","hostname":"agent","tags":["tag:aegis-agent"]}
            ]}"#,
        );
        let ledger = devices.ledger();
        let expected = Ledger::new(vec![Standing::new(
            NodeLabel::new("gate").unwrap(),
            Reach::new(
                ExitNode::Offered,
                Cidrs::new(vec![Cidr::new("10.0.0.0/24").unwrap()]),
            ),
            Reach::new(
                ExitNode::Declined,
                Cidrs::new(vec![Cidr::new("10.0.0.0/24").unwrap()]),
            ),
        )]);
        assert_eq!(ledger, expected);
    }

    #[test]
    fn only_tagged_stack_nodes_are_listed_with_their_tags_and_a_lower_case_name() {
        let devices = list(
            r#"{"devices":[
                {"id":"1","hostname":"Web","tags":["tag:a","tag:b"]},
                {"id":"2","hostname":"mine"},
                {"id":"3","hostname":"agent","tags":["tag:aegis-agent"]},
                {"id":"a/b","hostname":"evil","tags":["tag:a"]},
                {"id":"4","hostname":"Not A Label","tags":["tag:a"]}
            ]}"#,
        );
        let expected = TaggedDevices::new(vec![TaggedDevice::new(
            DeviceId::new("1").unwrap(),
            NodeLabel::new("web").unwrap(),
            CarriedTags::new(vec!["tag:a".to_owned(), "tag:b".to_owned()]),
        )]);
        assert_eq!(devices.tagged_devices(), expected);
    }

    #[test]
    fn an_empty_list_matches_nothing() {
        assert_eq!(list(r#"{"devices":[]}"#).ids_of("app"), Vec::<&str>::new());
    }
}
