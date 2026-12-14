//! The devices and capabilities a service may be granted beyond the plain compose allowlist.
//!
//! A stack declares them per service under `[privileges.<service>]` in `aegis.toml`, and a host
//! caps what any stack may declare with a [`Ceiling`] (#178).

use std::fmt;

use crate::value::{Place, ServiceName, ValueError, collection};

/// A device a service maps in, written exactly as in the compose `devices` list, such as
/// `/dev/dri:/dev/dri`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Device(String);

impl Device {
    /// Validate `value` and wrap it.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::Empty`] for an empty value, [`ValueError::ForbiddenChar`] for
    /// whitespace or a control character, and [`ValueError::NotAbsolute`] when it does not start
    /// with `/`.
    pub fn new(value: impl Into<String>) -> Result<Self, ValueError> {
        let value = value.into();
        check_device(&value)?;
        Ok(Self(value))
    }

    /// The device as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Device {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

fn check_device(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    if let Some(found) = value
        .chars()
        .find(|each| each.is_whitespace() || each.is_control())
    {
        return Err(ValueError::ForbiddenChar(found));
    }
    value
        .starts_with('/')
        .then_some(())
        .ok_or(ValueError::NotAbsolute)
}

/// A Linux capability a service adds, normalised to upper case without the `CAP_` prefix, so
/// `cap_sys_nice` and `SYS_NICE` are the same capability.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Capability(String);

impl Capability {
    /// Normalise `value` and wrap it.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::Empty`] when nothing is left after the `CAP_` prefix and
    /// [`ValueError::ForbiddenChar`] for a character other than letters, digits and `_`.
    pub fn new(value: &str) -> Result<Self, ValueError> {
        let upper = value.trim().to_ascii_uppercase();
        let bare = upper.strip_prefix("CAP_").unwrap_or(&upper);
        check_capability(bare)?;
        Ok(Self(bare.to_owned()))
    }

    /// The capability name, such as `SYS_NICE`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

fn check_capability(bare: &str) -> Result<(), ValueError> {
    if bare.is_empty() {
        return Err(ValueError::Empty);
    }
    let odd = bare
        .chars()
        .find(|each| !each.is_ascii_alphanumeric() && *each != '_');
    odd.map_or(Ok(()), |found| Err(ValueError::ForbiddenChar(found)))
}

collection!(
    /// Devices, in the order they were written.
    Devices,
    Device
);
collection!(
    /// Capabilities, in the order they were written.
    Capabilities,
    Capability
);

/// Devices and capabilities together: what a service asks for, what a stack declares for it or
/// what a host allows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grant {
    devices: Devices,
    capabilities: Capabilities,
}

impl Grant {
    /// A grant of `devices` and `capabilities`.
    #[must_use]
    pub const fn new(devices: Devices, capabilities: Capabilities) -> Self {
        Self {
            devices,
            capabilities,
        }
    }

    /// The devices.
    #[must_use]
    pub const fn devices(&self) -> &Devices {
        &self.devices
    }

    /// The capabilities.
    #[must_use]
    pub const fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Whether it holds no device and no capability.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.devices.is_empty() && self.capabilities.is_empty()
    }

    /// What this grant holds that `allowed` does not, in order and without repeats.
    #[must_use]
    pub fn beyond(&self, allowed: &Self) -> Self {
        let devices = lacking(self.devices.as_slice(), allowed.devices.as_slice());
        let capabilities = lacking(
            self.capabilities.as_slice(),
            allowed.capabilities.as_slice(),
        );
        Self::new(Devices::new(devices), Capabilities::new(capabilities))
    }

    /// The `aegis.toml` lines that declare this grant for `service`.
    #[must_use]
    pub fn declaration(&self, service: &ServiceName) -> String {
        let head = format!("[privileges.{service}]");
        let devices = (!self.devices.is_empty())
            .then(|| format!("devices = {}", quoted(self.devices.iter())));
        let added = (!self.capabilities.is_empty())
            .then(|| format!("cap_add = {}", quoted(self.capabilities.iter())));
        let lines: Vec<String> = std::iter::once(head).chain(devices).chain(added).collect();
        lines.join(" ")
    }

    /// The host variables that would allow this grant, only the ones it needs.
    #[must_use]
    pub fn variables(&self) -> String {
        let devices = (!self.devices.is_empty()).then_some("AEGIS_ALLOW_DEVICES");
        let added = (!self.capabilities.is_empty()).then_some("AEGIS_ALLOW_CAPS");
        let names: Vec<&str> = devices.into_iter().chain(added).collect();
        names.join(" and ")
    }
}

/// The `items` that `allowed` lacks, in order and without repeats.
fn lacking<Item: PartialEq + Clone>(items: &[Item], allowed: &[Item]) -> Vec<Item> {
    let first = |(position, item): &(usize, &Item)| {
        !items.iter().take(*position).any(|before| before == *item)
    };
    let missing = items.iter().enumerate().filter(first);
    let missing = missing.filter(|(_, item)| !allowed.contains(item));
    missing.map(|(_, item)| item.clone()).collect()
}

fn quoted<Item: fmt::Display>(items: impl Iterator<Item = Item>) -> String {
    let each: Vec<String> = items.map(|item| format!("\"{item}\"")).collect();
    format!("[{}]", each.join(", "))
}

impl fmt::Display for Grant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let devices = self
            .devices
            .iter()
            .map(|device| format!("device `{device}`"));
        let capabilities = self
            .capabilities
            .iter()
            .map(|capability| format!("capability `{capability}`"));
        let all: Vec<String> = devices.chain(capabilities).collect();
        formatter.write_str(&all.join(", "))
    }
}

/// What a stack declares one service may have, and where it wrote the declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceGrant {
    service: ServiceName,
    grant: Grant,
    place: Place,
}

impl ServiceGrant {
    /// The declaration of `grant` for `service`, written at `place`.
    #[must_use]
    pub const fn new(service: ServiceName, grant: Grant, place: Place) -> Self {
        Self {
            service,
            grant,
            place,
        }
    }

    /// The service.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// What it may have.
    #[must_use]
    pub const fn grant(&self) -> &Grant {
        &self.grant
    }

    /// Where the declaration is written.
    #[must_use]
    pub const fn place(&self) -> Place {
        self.place
    }
}

collection!(
    /// The `[privileges.<service>]` declarations of a stack.
    ServiceGrants,
    ServiceGrant
);

impl ServiceGrants {
    /// What the stack declares for `service`: nothing when it declares no table for it.
    #[must_use]
    pub fn for_service(&self, service: &ServiceName) -> Grant {
        let declared = self.iter().find(|each| each.service() == service);
        declared.map_or_default(|each| each.grant().clone())
    }
}

/// What a host allows any stack to declare, set by its operator outside git.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ceiling(Grant);

impl Ceiling {
    /// A ceiling that allows `grant`.
    #[must_use]
    pub const fn new(grant: Grant) -> Self {
        Self(grant)
    }

    /// What `declared` holds that the ceiling does not allow.
    #[must_use]
    pub fn exceeded_by(&self, declared: &Grant) -> Grant {
        declared.beyond(&self.0)
    }
}

/// Whether a service is `privileged`, which no declaration can allow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Elevation {
    /// The service is not `privileged`.
    #[default]
    Plain,
    /// The service is `privileged`, or says so in a way that cannot be read as `false`.
    Privileged,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(text: &str) -> Device {
        Device::new(text).unwrap()
    }

    fn capability(text: &str) -> Capability {
        Capability::new(text).unwrap()
    }

    #[test]
    fn a_capability_is_the_same_with_or_without_the_cap_prefix_and_in_any_case() {
        assert_eq!(capability("cap_sys_nice"), capability("SYS_NICE"));
        assert_eq!(capability("SYS_NICE").as_str(), "SYS_NICE");
    }

    #[test]
    fn a_device_must_be_an_absolute_path_without_whitespace() {
        assert_eq!(Device::new(""), Err(ValueError::Empty));
        assert_eq!(Device::new("dri"), Err(ValueError::NotAbsolute));
        assert_eq!(Device::new("/dev/a b"), Err(ValueError::ForbiddenChar(' ')));
        assert!(Device::new("/dev/dri:/dev/dri").is_ok());
    }

    #[test]
    fn an_empty_capability_is_refused() {
        assert_eq!(Capability::new("CAP_"), Err(ValueError::Empty));
        assert_eq!(
            Capability::new("NET ADMIN"),
            Err(ValueError::ForbiddenChar(' '))
        );
    }

    #[test]
    fn beyond_lists_what_the_other_grant_lacks_once() {
        let asked = Grant::new(
            Devices::new(vec![
                device("/dev/dri"),
                device("/dev/dri"),
                device("/dev/kvm"),
            ]),
            Capabilities::new(vec![capability("SYS_NICE")]),
        );
        let allowed = Grant::new(
            Devices::new(vec![device("/dev/kvm")]),
            Capabilities::default(),
        );
        let missing = asked.beyond(&allowed);
        assert_eq!(missing.devices().len(), 1);
        assert_eq!(missing.capabilities().len(), 1);
        assert!(asked.beyond(&asked).is_empty());
    }

    #[test]
    fn a_declaration_names_the_table_and_only_the_keys_it_needs() {
        let grant = Grant::new(
            Devices::new(vec![device("/dev/dri:/dev/dri")]),
            Capabilities::default(),
        );
        let service = ServiceName::new("plex").unwrap();
        assert_eq!(
            grant.declaration(&service),
            "[privileges.plex] devices = [\"/dev/dri:/dev/dri\"]"
        );
        assert_eq!(grant.variables(), "AEGIS_ALLOW_DEVICES");
    }
}
