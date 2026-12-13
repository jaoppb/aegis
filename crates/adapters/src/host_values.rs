//! The host-specific values a stack names as `${AEGIS_HOST_*}` instead of hard-coding them: the
//! uid and gid of the user running Docker, its home, its Docker socket and its runtime directory.
//!
//! The agent reads them from its environment, hands them to Compose and resolves the mounts that
//! start with one of them; `aegis validate` uses stand-in values, or the ones it is given.

use std::collections::BTreeMap;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;

use aegis_domain::{HostPath, Service, Setting};

/// The prefix every host variable shares.
const PREFIX: &str = "AEGIS_HOST_";

/// The variables Aegis provides, with a stand-in value for offline validation.
const KNOWN: [Known; 5] = [
    Known::number("AEGIS_HOST_UID", "1000"),
    Known::number("AEGIS_HOST_GID", "1000"),
    Known::path("AEGIS_HOST_HOME", "/home/aegis-host"),
    Known::path("AEGIS_HOST_DOCKER_SOCKET", "/run/user/1000/docker.sock"),
    Known::path("AEGIS_HOST_RUNTIME_DIR", "/run/user/1000"),
];

/// What a host variable holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Number,
    Path,
}

/// A variable Aegis provides.
struct Known {
    name: &'static str,
    stand_in: &'static str,
    kind: Kind,
}

impl Known {
    const fn number(name: &'static str, stand_in: &'static str) -> Self {
        Self {
            name,
            stand_in,
            kind: Kind::Number,
        }
    }

    const fn path(name: &'static str, stand_in: &'static str) -> Self {
        Self {
            name,
            stand_in,
            kind: Kind::Path,
        }
    }

    fn accepts(&self, value: &str) -> Result<(), String> {
        match self.kind {
            Kind::Number => number(value),
            Kind::Path => path(value),
        }
    }
}

fn number(value: &str) -> Result<(), String> {
    let digits = value.chars().all(|each| each.is_ascii_digit());
    if value.is_empty() || !digits {
        return Err("must be a number".to_owned());
    }
    Ok(())
}

fn path(value: &str) -> Result<(), String> {
    if value.contains(':') {
        return Err("must not contain `:`".to_owned());
    }
    HostPath::new(value)
        .map(|_| ())
        .map_err(|error| format!("must be an absolute plain path: {error}"))
}

fn known(name: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|each| each.name == name)
}

/// A host value that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostValueError {
    /// The name is not one of the host variables.
    #[error("`{0}` is not a host variable (known: {known})", known = names())]
    Unknown(String),
    /// The value does not fit the variable.
    #[error("{name}: {reason}")]
    Invalid {
        /// The variable.
        name: String,
        /// What is wrong with the value.
        reason: String,
    },
    /// A stack uses a variable this host does not provide.
    #[error("`${{{0}}}` is not provided by this host: set {0} in the environment of the agent")]
    Unset(String),
    /// A `NAME=VALUE` pair has no `=`.
    #[error("`{0}` is not NAME=VALUE")]
    NotAPair(String),
}

fn names() -> String {
    let all: Vec<&str> = KNOWN.iter().map(|each| each.name).collect();
    all.join(", ")
}

/// The host variables with the values they have on one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostValues(BTreeMap<String, String>);

impl HostValues {
    /// Stand-in values for every variable, for validation that has no host.
    #[must_use]
    pub fn stand_ins() -> Self {
        let each = KNOWN.iter();
        Self(
            each.map(|found| (found.name.to_owned(), found.stand_in.to_owned()))
                .collect(),
        )
    }

    /// No value at all: every `${AEGIS_HOST_*}` is refused.
    #[must_use]
    pub const fn none() -> Self {
        Self(BTreeMap::new())
    }

    /// The values of this host, from `lookup` (normally the process environment): the variables
    /// themselves and, when the socket's is not set, the `unix://` path of `DOCKER_HOST`. The
    /// agent's own `XDG_RUNTIME_DIR` is not the host's, so the runtime directory has no default.
    /// Variables that are not set stay unset.
    ///
    /// # Errors
    ///
    /// Returns a [`HostValueError`] when a value that is set does not fit its variable.
    pub fn from_lookup(lookup: &dyn Fn(&str) -> Option<String>) -> Result<Self, HostValueError> {
        read_values(lookup)
    }

    /// The values of the user running this process, for `aegis bootstrap`: the `AEGIS_HOST_*`
    /// variables when set, else the uid and gid that own the process, `HOME` and the socket and
    /// runtime directory as [`Self::from_lookup`] derives them.
    ///
    /// # Errors
    ///
    /// The same as [`Self::from_lookup`].
    pub async fn of_this_user() -> Result<Self, HostValueError> {
        let owner = tokio::fs::metadata("/proc/self").await.ok();
        Self::from_lookup(&|name| user_value(name, owner.as_ref()))
    }

    /// The values of this host, from the environment of the process.
    ///
    /// # Errors
    ///
    /// The same as [`Self::from_lookup`].
    pub fn from_environment() -> Result<Self, HostValueError> {
        Self::from_lookup(&|name| std::env::var(name).ok())
    }

    /// These values with `name` set to `value`.
    ///
    /// # Errors
    ///
    /// Returns a [`HostValueError`] when `name` is not a host variable or `value` does not fit it.
    pub fn with(mut self, name: &str, value: &str) -> Result<Self, HostValueError> {
        let found = known(name).ok_or_else(|| HostValueError::Unknown(name.to_owned()))?;
        found
            .accepts(value)
            .map_err(|reason| HostValueError::Invalid {
                name: name.to_owned(),
                reason,
            })?;
        self.0.insert(name.to_owned(), value.to_owned());
        Ok(self)
    }

    /// These values with a `NAME=VALUE` pair set.
    ///
    /// # Errors
    ///
    /// Returns a [`HostValueError`] when `pair` has no `=`, or as [`Self::with`].
    pub fn with_pair(self, pair: &str) -> Result<Self, HostValueError> {
        let (name, value) = pair
            .split_once('=')
            .ok_or_else(|| HostValueError::NotAPair(pair.to_owned()))?;
        self.with(name, value)
    }

    /// These values with the variables `other` sets in place of their own.
    #[must_use]
    pub fn overridden_by(mut self, other: &Self) -> Self {
        self.0.extend(other.0.clone());
        self
    }

    /// These values with the literal `AEGIS_HOST_*` the `environment:` of the agent's compose
    /// file `compose` sets. A value that interpolates (`${...}`) or is empty is not known without
    /// the host, so it keeps the value it has; a compose file that does not parse is left to the
    /// stack's own validation.
    ///
    /// # Errors
    ///
    /// Returns a [`HostValueError`] when a literal value does not fit its variable.
    pub fn declared_by(self, compose: &str) -> Result<Self, HostValueError> {
        declared(self, compose)
    }

    /// The variables and their values, to hand to Compose.
    #[must_use]
    pub const fn variables(&self) -> &BTreeMap<String, String> {
        &self.0
    }

    /// `source` with every `${AEGIS_HOST_*}` replaced by its value. Other text, including other
    /// variables, is left as it is.
    ///
    /// # Errors
    ///
    /// Returns a [`HostValueError`] when `source` uses a host variable this host does not provide
    /// or that does not exist.
    pub fn resolve(&self, source: &str) -> Result<String, HostValueError> {
        resolve_in(&self.0, source)
    }
}

/// `values` with the literal host variables of the agent's `compose` file.
fn declared(values: HostValues, compose: &str) -> Result<HostValues, HostValueError> {
    let Ok(summary) = crate::compose::parse(compose) else {
        return Ok(values);
    };
    let services = summary.services().iter();
    let settings = services.flat_map(Service::environment);
    let mut host = settings.filter(|setting| is_host_literal(setting));
    host.try_fold(values, apply_setting)
}

/// Whether a setting sets a host variable to a value known without the host.
fn is_host_literal(setting: &Setting) -> bool {
    known(setting.name().as_str()).is_some() && is_literal(setting.value().as_str())
}

fn apply_setting(values: HostValues, setting: &Setting) -> Result<HostValues, HostValueError> {
    values.with(setting.name().as_str(), setting.value().as_str())
}

/// Whether an environment value is known without the host: not empty and with no interpolation.
fn is_literal(value: &str) -> bool {
    !value.is_empty() && !value.contains('$')
}

/// The host variables `lookup` sets.
fn read_values(lookup: &dyn Fn(&str) -> Option<String>) -> Result<HostValues, HostValueError> {
    let read = |each: &Known| Some((each.name, set_value(each.name, lookup)?));
    let set: Vec<(&str, String)> = KNOWN.iter().filter_map(read).collect();
    let mut values = HostValues::none();
    for (name, value) in &set {
        values = values.with(name, value)?;
    }
    Ok(values)
}

/// `source` with every host variable replaced.
fn resolve_in(values: &BTreeMap<String, String>, source: &str) -> Result<String, HostValueError> {
    let Some(found) = next_variable(source) else {
        return Ok(source.to_owned());
    };
    let value = value_of(values, found.name)?;
    let rest = resolve_in(values, found.after)?;
    Ok(format!("{}{value}{rest}", found.before))
}

/// What `${name}` becomes: a host variable its value, any other variable itself.
fn value_of(values: &BTreeMap<String, String>, name: &str) -> Result<String, HostValueError> {
    if !name.starts_with(PREFIX) {
        return Ok(format!("${{{name}}}"));
    }
    if known(name).is_none() {
        return Err(HostValueError::Unknown(name.to_owned()));
    }
    let value = values.get(name);
    value
        .cloned()
        .ok_or_else(|| HostValueError::Unset(name.to_owned()))
}

/// A `${NAME}` in a text, with the text around it.
struct Reference<'text> {
    before: &'text str,
    name: &'text str,
    after: &'text str,
}

/// The next `${NAME}` of `text`.
fn next_variable(text: &str) -> Option<Reference<'_>> {
    let (before, opened) = text.split_once("${")?;
    let (name, after) = opened.split_once('}')?;
    Some(Reference {
        before,
        name,
        after,
    })
}

/// What the user running this process gives the variable `name`, when it has a value.
fn user_value(name: &str, owner: Option<&Metadata>) -> Option<String> {
    std::env::var(name).ok().or_else(|| this_user(name, owner))
}

/// What the owner of the process gives the variable `name`, when it has a value.
fn this_user(name: &str, owner: Option<&Metadata>) -> Option<String> {
    let home = std::env::var("HOME")
        .ok()
        .filter(|home| home.starts_with('/'));
    match name {
        "AEGIS_HOST_HOME" => home,
        "AEGIS_HOST_UID" => owner.map(|found| found.uid().to_string()),
        "AEGIS_HOST_GID" => owner.map(|found| found.gid().to_string()),
        _ => None,
    }
}

/// The value of `name` if it is set and not empty, from itself or its fallback.
fn set_value(name: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let value = lookup(name).or_else(|| fallback(name, lookup));
    value.filter(|text| !text.is_empty())
}

/// What a host variable defaults to when it is not set itself.
fn fallback(name: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    match name {
        "AEGIS_HOST_DOCKER_SOCKET" => {
            let host = lookup("DOCKER_HOST")?;
            host.strip_prefix("unix://").map(str::to_owned)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(pairs: &[(&str, &str)]) -> Result<HostValues, HostValueError> {
        let map: BTreeMap<String, String> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        HostValues::from_lookup(&|name| map.get(name).cloned())
    }

    #[test]
    fn a_variable_is_replaced_by_its_value() {
        let values = HostValues::stand_ins();
        let resolved = values.resolve("${AEGIS_HOST_HOME}/data").unwrap();
        assert_eq!(resolved, "/home/aegis-host/data");
    }

    #[test]
    fn another_variable_is_left_alone() {
        let values = HostValues::stand_ins();
        assert_eq!(values.resolve("${DATA}/x").unwrap(), "${DATA}/x");
    }

    #[test]
    fn a_host_variable_the_host_lacks_is_refused_by_name() {
        let error = HostValues::none().resolve("${AEGIS_HOST_UID}").unwrap_err();
        assert_eq!(error, HostValueError::Unset("AEGIS_HOST_UID".to_owned()));
    }

    #[test]
    fn a_host_variable_that_does_not_exist_is_refused() {
        let error = HostValues::stand_ins()
            .resolve("${AEGIS_HOST_HOM}")
            .unwrap_err();
        assert_eq!(error, HostValueError::Unknown("AEGIS_HOST_HOM".to_owned()));
    }

    #[test]
    fn the_socket_defaults_to_docker_host_and_the_runtime_dir_has_no_default() {
        let values = from(&[
            ("DOCKER_HOST", "unix:///run/user/1001/docker.sock"),
            ("XDG_RUNTIME_DIR", "/run/aegis-agent"),
        ])
        .unwrap();
        let resolved = values.resolve("${AEGIS_HOST_DOCKER_SOCKET}").unwrap();
        assert_eq!(resolved, "/run/user/1001/docker.sock");
        assert!(values.resolve("${AEGIS_HOST_RUNTIME_DIR}").is_err());
    }

    #[test]
    fn a_tcp_docker_host_gives_no_socket() {
        let values = from(&[("DOCKER_HOST", "tcp://127.0.0.1:2375")]).unwrap();
        assert!(values.resolve("${AEGIS_HOST_DOCKER_SOCKET}").is_err());
    }

    #[test]
    fn a_relative_home_is_refused() {
        let error = from(&[("AEGIS_HOST_HOME", "home/jao")]).unwrap_err();
        assert!(matches!(error, HostValueError::Invalid { .. }));
    }

    #[test]
    fn a_uid_that_is_not_a_number_is_refused() {
        assert!(from(&[("AEGIS_HOST_UID", "jao")]).is_err());
    }

    #[test]
    fn a_pair_sets_one_value_and_needs_an_equals_sign() {
        let values = HostValues::stand_ins()
            .with_pair("AEGIS_HOST_UID=1001")
            .unwrap();
        assert_eq!(values.resolve("${AEGIS_HOST_UID}").unwrap(), "1001");
        assert!(HostValues::stand_ins().with_pair("AEGIS_HOST_UID").is_err());
        assert!(HostValues::stand_ins().with_pair("OTHER=1").is_err());
    }
}
