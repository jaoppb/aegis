//! The JSON and form bodies of the Tailscale API.

use aegis_domain::{AegisRole, TailnetName, TailnetTag, TailnetTags};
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
    hostname: Option<String>,
    /// The device's full `MagicDNS` name, such as `app.taildfab0.ts.net`.
    name: Option<String>,
    tags: Option<Vec<String>>,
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
        let found = self.hostname.as_deref();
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
            .name
            .as_deref()?
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let (_, suffix) = full.split_once('.')?;
        let named = suffix.ends_with(MAGIC_DNS_ROOT);
        named.then(|| TailnetName::new(suffix).ok()).flatten()
    }
}

impl DeviceList {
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
    fn an_empty_list_matches_nothing() {
        assert_eq!(list(r#"{"devices":[]}"#).ids_of("app"), Vec::<&str>::new());
    }
}
