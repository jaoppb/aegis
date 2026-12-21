//! The names a controller answers to: its own `MagicDNS` name and tailnet addresses.
//!
//! A browser on an operator's device is an operator by `WhoIs` alone, so a request an operator
//! makes counts only when its `Host` is one of these names. That closes DNS rebinding: a page
//! under another name that resolves to the controller carries its own name in `Host`.

use std::collections::BTreeSet;
use std::future::Future;

use crate::source::Reason;

/// One name the controller answers to.
///
/// It is in the form [`OwnNames::accepts`] compares: lower case, without a trailing dot. An address is compared as text in the form `tailscale` and a browser
/// print it (compressed, lower case), so another spelling of it is not accepted.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct OwnName(String);

/// The name inside the brackets of an IPv6 `Host`, given what follows the opening bracket.
fn bracketed(rest: &str) -> Option<OwnName> {
    let (inside, after) = rest.split_once(']')?;
    let valid = after.is_empty() || after.starts_with(':');
    if !valid {
        return None;
    }
    OwnName::new(inside)
}

impl OwnName {
    /// The name `text` stands for: a host name or an address, in any case, with or without a
    /// trailing dot. `None` when nothing is left of it.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        let lowered = text.trim().to_ascii_lowercase();
        let bare = lowered.strip_suffix('.').unwrap_or(&lowered);
        (!bare.is_empty()).then(|| Self(bare.to_owned()))
    }

    /// The name as text: lower case, without a trailing dot.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether this is a DNS name with a domain, rather than a short label or an address.
    fn is_domain(&self) -> bool {
        let numeric = self
            .0
            .chars()
            .all(|part| part.is_ascii_digit() || part == '.');
        self.0.contains('.') && !self.0.contains(':') && !numeric
    }

    /// The name a `Host` header carries: the port dropped, an IPv6 address read out of its
    /// brackets. `None` for a header that holds no name.
    #[must_use]
    pub fn of_host(header: &str) -> Option<Self> {
        let trimmed = header.trim();
        let plain = trimmed
            .split_once(':')
            .map_or(trimmed, |(name, _port)| name);
        trimmed
            .strip_prefix('[')
            .map_or_else(|| Self::new(plain), bracketed)
    }
}

/// The names the controller answers to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnNames(BTreeSet<OwnName>);

impl OwnNames {
    /// The names of a node whose full `MagicDNS` name is `full` (none when `MagicDNS` is off) and
    /// whose tailnet addresses are `addresses`. The first label of the full name counts too.
    #[must_use]
    pub fn of_node<'text>(
        full: Option<&'text str>,
        addresses: impl IntoIterator<Item = &'text str>,
    ) -> Self {
        let label = full.and_then(|name| name.split('.').next());
        let names = full.into_iter().chain(label).chain(addresses);
        Self(names.filter_map(OwnName::new).collect())
    }

    /// The full `MagicDNS` name, the one a `ts.net` certificate is issued for. `None` when
    /// `MagicDNS` is off.
    #[must_use]
    pub fn full_name(&self) -> Option<OwnName> {
        self.0.iter().find(|name| name.is_domain()).cloned()
    }

    /// Whether the `Host` header `header` names the controller.
    #[must_use]
    pub fn accepts(&self, header: &str) -> bool {
        OwnName::of_host(header).is_some_and(|name| self.0.contains(&name))
    }
}

/// The controller's own names could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OwnNamesError {
    /// `tailscale` could not be run or its answer could not be read.
    #[error("cannot read the controller's own names: {0}")]
    Unavailable(Reason),
}

/// Where the controller reads its own names from.
pub trait OwnNameSource {
    /// The names the controller answers to now.
    ///
    /// # Errors
    ///
    /// Returns [`OwnNamesError::Unavailable`] when the names could not be read.
    fn read(&self) -> impl Future<Output = Result<OwnNames, OwnNamesError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> OwnNames {
        OwnNames::of_node(
            Some("Ctl.tail1234.ts.net."),
            ["100.64.0.7", "fd7a:115c:a1e0::7"],
        )
    }

    fn all_accepted(names: &OwnNames, hosts: &[&str]) -> bool {
        hosts.iter().all(|host| names.accepts(host))
    }

    fn none_accepted(names: &OwnNames, hosts: &[&str]) -> bool {
        hosts.iter().all(|host| !names.accepts(host))
    }

    #[test]
    fn the_full_name_its_first_label_and_the_addresses_are_accepted() {
        let hosts = [
            "ctl.tail1234.ts.net",
            "ctl",
            "100.64.0.7",
            "[fd7a:115c:a1e0::7]",
        ];
        assert!(all_accepted(&node(), &hosts));
    }

    #[test]
    fn the_full_name_is_the_one_with_a_domain() {
        let full = node().full_name().map(|name| name.as_str().to_owned());
        assert_eq!(full.as_deref(), Some("ctl.tail1234.ts.net"));
    }

    #[test]
    fn a_node_without_magic_dns_has_no_full_name() {
        let names = OwnNames::of_node(None, ["100.64.0.7", "fd7a:115c:a1e0::7"]);
        assert_eq!(names.full_name(), None);
    }

    #[test]
    fn a_port_a_trailing_dot_and_upper_case_are_dropped() {
        let hosts = [
            "CTL:7480",
            "ctl.tail1234.ts.net.:7480",
            "[FD7A:115C:A1E0::7]:7480",
        ];
        assert!(all_accepted(&node(), &hosts));
    }

    #[test]
    fn a_look_alike_foreign_absent_or_unparsable_host_is_not_accepted() {
        let hosts = [
            "ctl.tail1234.ts.net.evil.example",
            "evil.example",
            "",
            ":7480",
            "[fd7a:115c:a1e0::7",
            "[fd7a:115c:a1e0::7]x",
            "100.64.0.8",
        ];
        assert!(none_accepted(&node(), &hosts));
    }

    #[test]
    fn a_node_without_a_magic_dns_name_is_known_by_its_addresses() {
        let names = OwnNames::of_node(None, ["100.64.0.7"]);
        assert!(names.accepts("100.64.0.7:80"));
        assert!(!names.accepts("ctl"));
    }
}
