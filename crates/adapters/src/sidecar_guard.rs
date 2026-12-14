//! The narrow allowlist of the override Aegis generates for a tailnet node.
//!
//! The override is not a hand-written stack, so the fail-closed compose allowlist (see
//! [`crate::allowlist`], which rejects `devices` and the like) does not read it. It is the one
//! place that gets the TUN device and `NET_ADMIN`, so it is checked against a list of its own
//! right before it is placed: the sidecar service has exactly those two privileges and nothing
//! else of the privileged kind, no other service has any, no service mounts a host path, and the
//! document has only the top-level keys Aegis writes. A renderer bug cannot widen them (#70).

use aegis_application::{
    FORWARD_IPV4, FORWARD_IPV6, SIDECAR_CAPABILITY, TUN_DEVICE, tailscale_service_of,
};
use aegis_domain::{NodeLabel, TunnelMode};
use serde_norway::{Mapping, Value};

/// The top-level keys the override may have.
const TOP: &[&str] = &["services", "volumes", "configs"];

/// The service keys that widen what a container may do on its host. Only the sidecar has any,
/// and only `devices`, `cap_add` and the forwarding `sysctls` with the values it is pinned to.
const PRIVILEGED: &[&str] = &[
    "devices",
    "cap_add",
    "privileged",
    "security_opt",
    "device_cgroup_rules",
    "pid",
    "ipc",
    "uts",
    "userns_mode",
    "cgroup",
    "cgroup_parent",
    "sysctls",
];

/// Why an override is not the one Aegis means to generate.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Violation(String);

impl Violation {
    const fn new(text: String) -> Self {
        Self(text)
    }
}

/// Accept `yaml`, the override of `node` run in `mode`, only if it stays inside the narrow
/// allowlist. A userspace sidecar has none of the privileges, so it is pinned to nothing.
///
/// # Errors
///
/// Returns a [`Violation`] naming the first service or key outside the allowlist, or when the text
/// is not the YAML mapping of an override.
pub fn check(yaml: &str, node: &NodeLabel, mode: TunnelMode) -> Result<(), Violation> {
    let document: Value = serde_norway::from_str(yaml)
        .map_err(|error| Violation::new(format!("it is not YAML: {error}")))?;
    let top = mapping(&document, "the document")?;
    top.keys()
        .try_for_each(|key| known_top_key(key.as_str().unwrap_or_default()))?;
    let services = top
        .get("services")
        .ok_or_else(|| Violation::new("it has no services".to_owned()))?;
    let sidecar = tailscale_service_of(node);
    mapping(services, "`services`")?
        .iter()
        .try_for_each(|(name, keys)| {
            Service::read(name, keys, &Sidecar::new(&sidecar, mode))?.check()
        })
}

fn mapping<'doc>(value: &'doc Value, what: &str) -> Result<&'doc Mapping, Violation> {
    value
        .as_mapping()
        .ok_or_else(|| Violation::new(format!("{what} is not a mapping")))
}

fn known_top_key(key: &str) -> Result<(), Violation> {
    let known = TOP.contains(&key);
    known
        .then_some(())
        .ok_or_else(|| Violation::new(format!("top-level key `{key}` is not one Aegis writes")))
}

/// Whether a service is the sidecar, the only one that has privileges, and which tunnel mode it
/// runs in.
#[derive(Debug, Clone, Copy)]
enum Role {
    Sidecar(TunnelMode),
    Other,
}

/// The name of the sidecar service of a node and the mode it runs in.
struct Sidecar<'name> {
    name: &'name str,
    mode: TunnelMode,
}

impl<'name> Sidecar<'name> {
    const fn new(name: &'name str, mode: TunnelMode) -> Self {
        Self { name, mode }
    }
}

impl Role {
    /// What the role is pinned to for `key`: nothing for any key but the sidecar's three.
    fn pinned(self, key: &str) -> Option<&'static [&'static str]> {
        match (self, key) {
            (Self::Sidecar(TunnelMode::Kernel), "devices") => Some(&[TUN_DEVICE]),
            (Self::Sidecar(TunnelMode::Kernel), "cap_add") => Some(&[SIDECAR_CAPABILITY]),
            (Self::Sidecar(TunnelMode::Kernel), "sysctls") => Some(&[FORWARD_IPV4, FORWARD_IPV6]),
            _ => None,
        }
    }

    /// Whether the sidecar may leave `key` out: only the forwarding `sysctls`, which a node that
    /// advertises nothing does not get.
    fn optional(self, key: &str) -> bool {
        matches!((self, key), (Self::Sidecar(TunnelMode::Kernel), "sysctls"))
    }
}

fn role_of(name: &str, sidecar: &Sidecar<'_>) -> Role {
    if name == sidecar.name {
        return Role::Sidecar(sidecar.mode);
    }
    Role::Other
}

/// One service of the override.
struct Service<'doc> {
    name: &'doc str,
    keys: &'doc Mapping,
    role: Role,
}

impl<'doc> Service<'doc> {
    fn read(
        name: &'doc Value,
        service: &'doc Value,
        sidecar: &Sidecar<'_>,
    ) -> Result<Self, Violation> {
        let name = name.as_str().unwrap_or_default();
        let keys = mapping(service, &format!("service `{name}`"))?;
        let role = role_of(name, sidecar);
        Ok(Self { name, keys, role })
    }

    fn check(&self) -> Result<(), Violation> {
        PRIVILEGED
            .iter()
            .try_for_each(|key| self.check_privilege(key))?;
        self.keys
            .get("volumes")
            .map_or(Ok(()), |volumes| self.check_volumes(volumes))
    }

    fn violation(&self, text: &str) -> Violation {
        Violation::new(format!("service `{}` {text}", self.name))
    }

    fn check_privilege(&self, key: &str) -> Result<(), Violation> {
        let found = self.keys.get(key).map(strings);
        let matches = match (found, self.role.pinned(key)) {
            (None, None) => true,
            (None, Some(_)) => self.role.optional(key),
            (Some(Some(values)), Some(only)) => values == only,
            _ => false,
        };
        let wrong = || self.violation(&format!("may not set `{key}` to what it does"));
        matches.then_some(()).ok_or_else(wrong)
    }

    fn check_volumes(&self, volumes: &Value) -> Result<(), Violation> {
        let not_short = || self.violation("has a volume that is not a short string");
        let mounts = strings(volumes).ok_or_else(not_short)?;
        mounts.iter().try_for_each(|mount| self.named_volume(mount))
    }

    /// A short volume whose source is a named volume, never a host path.
    fn named_volume(&self, mount: &str) -> Result<(), Violation> {
        let source = mount.split(':').next().unwrap_or_default();
        let host = source.starts_with(['/', '.', '~']);
        let mounted = || self.violation(&format!("mounts the host path `{source}`"));
        (!host).then_some(()).ok_or_else(mounted)
    }
}

/// The entries of a sequence of strings, or `None` for anything else.
fn strings(value: &Value) -> Option<Vec<&str>> {
    let entries = value.as_sequence()?;
    entries.iter().map(Value::as_str).collect()
}
