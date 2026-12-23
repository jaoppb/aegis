//! The adapter of the [`WhoIs`] port: `whois` of the `tailscaled` local API.

use std::time::Duration;

use aegis_application::{PeerAddress, Reason, WhoIs, WhoIsError};
use aegis_domain::{HostName, Login, PeerIdentity, TailnetTag, TailnetTags};
use reqwest::StatusCode;
use serde::Deserialize;

use crate::tailscale::{Answer, LocalApi, LocalApiError};

/// How long `tailscaled` may take before the lookup counts as failed.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolves peers by asking the local `tailscaled`.
#[derive(Debug, Clone)]
pub struct TailscaleWhois {
    local: LocalApi,
}

impl TailscaleWhois {
    /// The adapter that asks the `tailscaled` of the environment.
    ///
    /// # Errors
    ///
    /// The [`LocalApiError`] of [`LocalApi::from_environment`].
    pub fn new() -> Result<Self, LocalApiError> {
        LocalApi::from_environment().map(Self::asking)
    }

    /// The adapter that asks `local`.
    #[must_use]
    pub const fn asking(local: LocalApi) -> Self {
        Self { local }
    }
}

impl WhoIs for TailscaleWhois {
    async fn identify(&self, peer: &PeerAddress) -> Result<PeerIdentity, WhoIsError> {
        let target = format!("/localapi/v0/whois?addr={peer}");
        let answer = self.local.get(&target, LOOKUP_TIMEOUT).await;
        let answer = answer.map_err(|_| unavailable(&"tailscaled cannot be reached"))?;
        identity_in(&answer)
    }
}

/// The identity `tailscaled` answered, or why there is none. The body of a refusal is dropped.
fn identity_in(answer: &Answer) -> Result<PeerIdentity, WhoIsError> {
    match answer.status() {
        StatusCode::OK => parse_identity(answer.body()),
        StatusCode::NOT_FOUND => Err(WhoIsError::Unknown),
        status => Err(unavailable(&format_args!(
            "tailscaled answered {}",
            status.as_u16()
        ))),
    }
}

fn unavailable(cause: &impl std::fmt::Display) -> WhoIsError {
    WhoIsError::Unavailable(Reason::new(cause))
}

#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "Node")]
    node: Option<Node>,
    #[serde(rename = "UserProfile")]
    user: Option<User>,
}

#[derive(Deserialize)]
struct User {
    #[serde(rename = "LoginName")]
    login: Option<String>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "Tags")]
    tags: Option<Vec<String>>,
}

/// The first label of a `MagicDNS` name such as `jao-server.tail1234.ts.net.`, when it is a valid
/// host name.
fn node_name(name: Option<&str>) -> Option<HostName> {
    let label = name?.split('.').next()?;
    HostName::new(label).ok()
}

/// Read the identity out of the JSON `tailscaled` answered. A node without tags (a
/// user-owned node) is an identity with no tags and the login of its owner; a tag that is not a
/// valid ACL tag can never match a required one, so it is dropped. A node that lists any tag at
/// all belongs to the tailnet, not to a person, so its login is ignored. The first label of the
/// node's name, when valid, is the name it has on the tailnet.
fn parse_identity(json: &[u8]) -> Result<PeerIdentity, WhoIsError> {
    let reply: Reply = serde_json::from_slice(json)
        .map_err(|_| unavailable(&"the reply of tailscaled is not readable"))?;
    let node = reply
        .node
        .ok_or_else(|| unavailable(&"the reply has no node"))?;
    let name = node_name(node.name.as_deref());
    let tags = node.tags.unwrap_or_default();
    let owned_by_person = tags.is_empty();
    let valid = tags.into_iter().filter_map(|tag| TailnetTag::new(tag).ok());
    let identity = PeerIdentity::new(valid.collect::<TailnetTags>());
    let identity = match name {
        Some(host) => identity.with_node(host),
        None => identity,
    };
    let login = reply.user.and_then(|user| user.login);
    let owner = login.and_then(|name| Login::new(&name).ok());
    Ok(match owner {
        Some(owner) if owned_by_person => identity.with_login(owner),
        _ => identity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str) -> TailnetTag {
        TailnetTag::new(name).unwrap()
    }

    #[test]
    fn a_tagged_node_carries_its_tags() {
        let json = br#"{"Node":{"Name":"a.ts.net.","Tags":["tag:aegis-agent","tag:other"]},"UserProfile":{}}"#;
        let peer = parse_identity(json).unwrap();
        assert!(peer.has_tag(&tag("tag:aegis-agent")));
        assert!(peer.has_tag(&tag("tag:other")));
    }

    #[test]
    fn a_user_owned_node_has_no_tags() {
        let null_tags = parse_identity(br#"{"Node":{"Tags":null}}"#).unwrap();
        let no_tags = parse_identity(br#"{"Node":{}}"#).unwrap();
        assert_eq!(null_tags, PeerIdentity::default());
        assert_eq!(no_tags, PeerIdentity::default());
    }

    #[test]
    fn a_user_owned_node_carries_the_login_of_its_owner() {
        let json = br#"{"Node":{"Tags":null},"UserProfile":{"LoginName":"Ada@Example.com"}}"#;
        let peer = parse_identity(json).unwrap();
        let operators = aegis_domain::Logins::parse_list("ada@example.com").unwrap();
        assert!(peer.is_operator(&operators));
    }

    #[test]
    fn a_tagged_node_ignores_the_login_of_its_profile() {
        let json = br#"{"Node":{"Tags":["tag:aegis-agent"]},"UserProfile":{"LoginName":"ada@example.com"}}"#;
        let peer = parse_identity(json).unwrap();
        let operators = aegis_domain::Logins::parse_list("ada@example.com").unwrap();
        assert!(!peer.is_operator(&operators));
        assert!(peer.has_tag(&tag("tag:aegis-agent")));
    }

    #[test]
    fn a_node_whose_only_tags_are_invalid_is_still_not_a_person() {
        let json = br#"{"Node":{"Tags":["bogus"]},"UserProfile":{"LoginName":"ada@example.com"}}"#;
        let peer = parse_identity(json).unwrap();
        let operators = aegis_domain::Logins::parse_list("ada@example.com").unwrap();
        assert!(!peer.is_operator(&operators));
    }

    #[test]
    fn invalid_tags_are_dropped() {
        let peer = parse_identity(br#"{"Node":{"Tags":["aegis-agent"]}}"#).unwrap();
        assert_eq!(peer, PeerIdentity::default());
    }

    #[test]
    fn a_reply_without_a_node_is_a_failed_lookup() {
        assert!(matches!(
            parse_identity(b"{}"),
            Err(WhoIsError::Unavailable(_))
        ));
        assert!(matches!(
            parse_identity(b"not json"),
            Err(WhoIsError::Unavailable(_))
        ));
    }

    #[test]
    fn the_first_label_of_the_node_name_is_its_name_on_the_tailnet() {
        let json = br#"{"Node":{"Name":"jao-server.tail1.ts.net.","Tags":["tag:aegis-agent"]}}"#;
        let peer = parse_identity(json).unwrap();
        assert_eq!(peer.node().unwrap().as_str(), "jao-server");
    }

    #[test]
    fn a_node_without_a_valid_name_has_none() {
        let json = br#"{"Node":{"Name":"..ts.net.","Tags":["tag:aegis-agent"]}}"#;
        assert!(parse_identity(json).unwrap().node().is_none());
        let json = br#"{"Node":{"Tags":["tag:aegis-agent"]}}"#;
        assert!(parse_identity(json).unwrap().node().is_none());
    }
}
