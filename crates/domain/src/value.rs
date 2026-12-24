//! Validated value types: newtypes over the primitives the desired state is made of.

use std::fmt;
use std::num::{NonZeroU16, NonZeroUsize};

/// Why a raw value was rejected by a newtype constructor.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValueError {
    /// The value is empty.
    #[error("value is empty")]
    Empty,
    /// The value contains a character a name may not contain.
    #[error("forbidden character {0:?}")]
    ForbiddenChar(char),
    /// A path that must be relative is absolute.
    #[error("path must be relative")]
    NotRelative,
    /// A path that must be absolute is relative.
    #[error("path must be absolute")]
    NotAbsolute,
    /// A path climbs out of its root with a `..` segment.
    #[error("path must not contain `..`")]
    Traversal,
    /// A path starts with `~`, which Compose expands to the host's home directory.
    #[error("path must not start with `~`")]
    HomeRelative,
    /// A path holds a `$`, so Compose would interpolate it after validation.
    #[error("path must not contain `$`")]
    Interpolation,
    /// A tailnet tag does not start with `tag:` or has no name after it.
    #[error("tailnet tag must look like `tag:<name>`")]
    BadTag,
    /// A port is zero.
    #[error("port must not be zero")]
    ZeroPort,
    /// A commit id is not 7 to 64 characters long.
    #[error("commit must be 7 to 64 hex digits")]
    BadCommit,
    /// A value does not start with the prefix its kind needs, such as `age1`.
    #[error("value does not start with the expected prefix")]
    BadPrefix,
    /// A controller URL is not `https`: the controller serves TLS only.
    #[error(
        "the controller URL must be https:// and name the controller's full MagicDNS name, such as https://ctl.tailnet.ts.net:7480"
    )]
    NotHttps,
    /// An agent URL is plain `http` to a host that is not the machine itself: agents serve TLS.
    #[error(
        "the agent URL must be https:// and name the agent's full MagicDNS name, such as https://host-aegis-agent.tailnet.ts.net:7480"
    )]
    AgentNotHttps,
    /// The controller URL is not a `<node>.<tailnet>.ts.net` name, so the tailnet of the agents
    /// cannot be told from it.
    #[error(
        "the controller URL must be a full MagicDNS name such as https://ctl.tailnet.ts.net:7480, whose tailnet the agents' URLs are built from"
    )]
    NoTailnet,
    /// A URL carries credentials, which would end up in a process list or a git config.
    #[error("URL must not carry credentials; use an SSH key or a credential helper")]
    EmbeddedPassword,
    /// A DNS name is not made of non-empty lower-case labels of letters, digits and inner `-`.
    #[error("name must be lower-case DNS labels")]
    BadDnsName,
    /// A route path does not start with `/`, ends with one, or holds a character other than
    /// letters, digits, `-`, `_`, `.`, `~` and `/`.
    #[error(
        "route path must start with `/`, may not end with one and holds only letters, digits and `-_.~/`"
    )]
    BadRoutePath,
    /// A version range is not valid semver range syntax.
    #[error("not a semver range")]
    BadRange,
    /// A tag pattern is not a valid regular expression.
    #[error("not a regular expression")]
    BadPattern,
    /// A digest is not `<algorithm>:<hex>`.
    #[error("digest must look like `sha256:<hex>`")]
    BadDigest,
    /// A tag holds a character a registry tag may not contain.
    #[error("tag holds only letters, digits, `_`, `-` and `.`")]
    BadImageTag,
    /// A backup interval is not a count and a unit (`s`, `m`, `h` or `d`) of at least a minute.
    #[error("interval must be a count and a unit of s, m, h or d, and at least a minute")]
    BadInterval,
    /// A backup keeps no archive at all.
    #[error("keep must be at least 1")]
    ZeroKeep,
    /// A network is not an IPv4 or IPv6 address with a prefix length and no host bits, such as
    /// `192.168.1.0/24`.
    #[error("network must look like `<address>/<prefix>` with no host bits, such as 10.0.0.0/24")]
    BadCidr,
    /// A certificate owner is not `<uid>:<gid>` of two numbers.
    #[error("owner must look like `<uid>:<gid>`, such as 1000:1000")]
    BadOwner,
    /// A network has a prefix length of zero: it is a default route, which a node advertises as
    /// an exit node.
    #[error("a default route is advertised with `exit_node = true`, not as a route")]
    DefaultRoute,
}

const fn is_name_char(candidate: char) -> bool {
    candidate.is_ascii_alphanumeric() || matches!(candidate, '-' | '_' | '.')
}

/// A name usable as a directory, compose service or volume name. A leading `.` is rejected so a
/// dotfile never passes for a host or a stack.
fn validate_name(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    let forbidden = value.chars().enumerate().find(|&(position, candidate)| {
        !is_name_char(candidate) || (position == 0 && candidate == '.')
    });
    forbidden.map_or(Ok(()), |(_, candidate)| {
        Err(ValueError::ForbiddenChar(candidate))
    })
}

/// Reject `..` segments, and `$` because Compose interpolates it after validation.
fn reject_unsafe_path(value: &str) -> Result<(), ValueError> {
    if value.contains('$') {
        return Err(ValueError::Interpolation);
    }
    if value.starts_with('~') {
        return Err(ValueError::HomeRelative);
    }
    if value.split('/').any(|segment| segment == "..") {
        return Err(ValueError::Traversal);
    }
    Ok(())
}

fn validate_relative(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    if value.starts_with('/') {
        return Err(ValueError::NotRelative);
    }
    reject_unsafe_path(value)
}

fn validate_declared(value: &str) -> Result<(), ValueError> {
    validate_non_empty(value)?;
    if value.contains('$') {
        return Err(ValueError::Interpolation);
    }
    Ok(())
}

fn validate_absolute(value: &str) -> Result<(), ValueError> {
    if !value.starts_with('/') {
        return Err(ValueError::NotAbsolute);
    }
    reject_unsafe_path(value)
}

const fn validate_non_empty(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    Ok(())
}

fn validate_text(value: &str) -> Result<(), ValueError> {
    if value.contains('\0') {
        return Err(ValueError::ForbiddenChar('\0'));
    }
    Ok(())
}

fn validate_tag(value: &str) -> Result<(), ValueError> {
    let name = value.strip_prefix("tag:").ok_or(ValueError::BadTag)?;
    validate_name(name).map_err(|_| ValueError::BadTag)
}

fn is_dns_label(label: &str) -> bool {
    let edge = |candidate: char| candidate.is_ascii_lowercase() || candidate.is_ascii_digit();
    let inner = |candidate: char| edge(candidate) || candidate == '-';
    let bounded = label.starts_with(edge) && label.ends_with(edge);
    bounded && label.chars().all(inner) && label.len() <= 63
}

/// One DNS label, such as a node hostname.
fn validate_label(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    is_dns_label(value)
        .then_some(())
        .ok_or(ValueError::BadDnsName)
}

/// A dotted DNS name, such as the `taildfab0.ts.net` suffix of a tailnet.
fn validate_dns_name(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    value
        .split('.')
        .all(is_dns_label)
        .then_some(())
        .ok_or(ValueError::BadDnsName)
}

/// A URL path prefix a route serves, such as `/grafana`: literal, with no wildcard.
fn validate_route_path(value: &str) -> Result<(), ValueError> {
    let literal =
        |candidate: char| candidate.is_ascii_alphanumeric() || "-_.~/".contains(candidate);
    let rooted = value.starts_with('/');
    let closed = value.len() > 1 && value.ends_with('/');
    let climbs = value
        .split('/')
        .any(|segment| segment == ".." || segment == ".");
    let doubled = value.contains("//");
    let valid = rooted && !closed && !climbs && !doubled && value.chars().all(literal);
    valid.then_some(()).ok_or(ValueError::BadRoutePath)
}

/// An IPv4 or IPv6 network with a non-zero prefix and no host bits set.
fn validate_cidr(value: &str) -> Result<(), ValueError> {
    let (address, length) = value.split_once('/').ok_or(ValueError::BadCidr)?;
    let length: u8 = length.parse().map_err(|_| ValueError::BadCidr)?;
    let version6 = ipv6_bits(address);
    let bits = version6.or_else(|| ipv4_bits(address));
    let bits = bits.ok_or(ValueError::BadCidr)?;
    let width: u8 = if version6.is_some() { 128 } else { 32 };
    let host = width.checked_sub(length).ok_or(ValueError::BadCidr)?;
    if length == 0 {
        return Err(ValueError::DefaultRoute);
    }
    let low = 1_u128
        .checked_shl(u32::from(host))
        .and_then(|bit| bit.checked_sub(1))
        .unwrap_or(u128::MAX);
    (bits & low == 0).then_some(()).ok_or(ValueError::BadCidr)
}

fn ipv4_bits(address: &str) -> Option<u128> {
    let octets: Vec<&str> = address.split('.').collect();
    if octets.len() != 4 {
        return None;
    }
    octets.iter().try_fold(0_u128, |bits, octet| {
        let digits = octet.bytes().all(|byte| byte.is_ascii_digit());
        let octet: u8 = octet.parse().ok().filter(|_| digits)?;
        Some(bits << 8 | u128::from(octet))
    })
}

/// A colon-separated IPv6 address, with at most one `::` and no embedded IPv4 part.
fn ipv6_bits(address: &str) -> Option<u128> {
    let (head, tail) = match address.split_once("::") {
        Some((head, tail)) if !tail.contains("::") => (head, Some(tail)),
        Some(_) => return None,
        None => (address, None),
    };
    let front = groups(head)?;
    let back = tail.map_or(Some(Vec::new()), groups)?;
    let used = front.len().checked_add(back.len())?;
    let missing = 8_usize.checked_sub(used)?;
    if (tail.is_none() && missing != 0) || (tail.is_some() && missing == 0) {
        return None;
    }
    let zeros = std::iter::repeat_n(0, missing);
    let all = front.into_iter().chain(zeros).chain(back);
    Some(all.fold(0_u128, |bits, group| bits << 16 | u128::from(group)))
}

fn groups(text: &str) -> Option<Vec<u16>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    text.split(':')
        .map(|group| {
            let digits = !group.is_empty() && group.len() <= 4;
            let valid = group.bytes().all(|byte| byte.is_ascii_hexdigit());
            u16::from_str_radix(group, 16)
                .ok()
                .filter(|_| digits && valid)
        })
        .collect()
}

macro_rules! string_newtype {
    ($(#[$meta:meta])* $name:ident, $validate:path) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// Validate `value` and wrap it.
            ///
            /// # Errors
            ///
            /// Returns a [`ValueError`] when `value` is not valid for this type.
            pub fn new(value: impl Into<String>) -> Result<Self, ValueError> {
                let value = value.into();
                $validate(&value)?;
                Ok(Self(value))
            }

            /// The validated string.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

string_newtype!(
    /// A network a node advertises, such as `192.168.1.0/24`.
    Cidr,
    validate_cidr
);
string_newtype!(
    /// The name of a host: the directory under `hosts/`.
    HostName,
    validate_name
);
string_newtype!(
    /// The name of a stack: the directory under a host.
    StackName,
    validate_name
);
string_newtype!(
    /// The name of a compose service.
    ServiceName,
    validate_name
);
string_newtype!(
    /// The name of a top-level compose secret.
    SecretName,
    validate_name
);
string_newtype!(
    /// The name of one file a deploy places for a stack, such as `env-web-0`.
    SlotName,
    validate_name
);
/// The prefix of the slot that keeps a file secret for as long as its stack exists.
const KEPT_PREFIX: &str = "secret-";

impl SlotName {
    /// The slot of the decrypted copy of the file secret `secret`, which outlives the deploy that
    /// places it, so Docker can restart the containers that mount it.
    #[must_use]
    pub fn kept(secret: &SecretName) -> Self {
        Self(format!("{KEPT_PREFIX}{secret}"))
    }

    /// Whether `name` is the slot of a file secret, which stays until its stack no longer
    /// declares it.
    #[must_use]
    pub fn is_kept(name: &str) -> bool {
        name.starts_with(KEPT_PREFIX)
    }
}

string_newtype!(
    /// The name of a compose named volume.
    VolumeName,
    validate_name
);
string_newtype!(
    /// A path relative to the repository root, or to a stack directory, that never leaves it.
    RepoPath,
    validate_relative
);
string_newtype!(
    /// A path exactly as a compose file declares it: it may be absolute or climb out of the stack
    /// directory, which is what validation checks.
    DeclaredPath,
    validate_declared
);
string_newtype!(
    /// An absolute path on the host.
    HostPath,
    validate_absolute
);
string_newtype!(
    /// An absolute path inside a container.
    ContainerPath,
    validate_absolute
);
string_newtype!(
    /// The name of an environment variable a service sets.
    VariableName,
    validate_non_empty
);
string_newtype!(
    /// The text an environment variable is set to, exactly as the compose file writes it, which
    /// may be empty or interpolated.
    VariableValue,
    validate_text
);

impl HostPath {
    /// Whether `other` is this path or lies below it, segment by segment.
    #[must_use]
    pub fn covers(&self, other: &Self) -> bool {
        let root = self.as_str().trim_end_matches('/');
        let below = other.as_str().strip_prefix(root);
        below.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }
}
string_newtype!(
    /// A Tailscale ACL tag such as `tag:aegis-agent`.
    TailnetTag,
    validate_tag
);

string_newtype!(
    /// The DNS label of a tailnet node: its hostname.
    NodeLabel,
    validate_label
);
string_newtype!(
    /// The URL path prefix a route of a tailnet node serves, such as `/grafana`.
    RoutePath,
    validate_route_path
);
string_newtype!(
    /// The `MagicDNS` suffix of a tailnet, such as `taildfab0.ts.net`.
    TailnetName,
    validate_dns_name
);

string_newtype!(
    /// The image reference of a service, such as `ghcr.io/jaoppb/aegis-agent:1.2`.
    ImageRef,
    validate_non_empty
);
/// Decrypted text that must never reach a log, an error or a serialized form: its `Debug` and
/// `Display` are redacted and it has no `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wrap decrypted `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The plaintext. Call it only to hand the text to a file or a process.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// `text` with the whole secret, and the value of each `NAME=value` line of it, replaced.
    #[must_use]
    pub fn redact(&self, text: &str) -> String {
        let values = self
            .0
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(_, value)| value);
        let quoted = values.map(|value| value.trim().trim_matches(['"', '\'']));
        let parts = std::iter::once(self.0.trim()).chain(quoted);
        parts
            .filter(|part| !part.is_empty())
            .fold(text.to_owned(), |clean, part| clean.replace(part, "***"))
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(***)")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("***")
    }
}

/// The text of a `compose.yaml` exactly as written in the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeSource(String);

impl ComposeSource {
    /// Wrap `text` unchanged.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A sequence of `$item` values that is a type of its own, so no struct mixes a collection with
/// other fields.
macro_rules! collection {
    ($(#[$meta:meta])* $name:ident, $item:ty) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        pub struct $name(Vec<$item>);

        impl $name {
            /// Wrap `items`, keeping their order.
            #[must_use]
            pub const fn new(items: Vec<$item>) -> Self {
                Self(items)
            }

            /// The items in order.
            pub fn iter(&self) -> std::slice::Iter<'_, $item> {
                self.0.iter()
            }

            /// The items as a slice.
            #[must_use]
            pub fn as_slice(&self) -> &[$item] {
                &self.0
            }

            /// The number of items.
            #[must_use]
            pub const fn len(&self) -> usize {
                self.0.len()
            }

            /// Whether there are no items.
            #[must_use]
            pub const fn is_empty(&self) -> bool {
                self.0.is_empty()
            }
        }

        impl IntoIterator for $name {
            type Item = $item;
            type IntoIter = std::vec::IntoIter<$item>;

            fn into_iter(self) -> Self::IntoIter {
                self.0.into_iter()
            }
        }

        impl<'items> IntoIterator for &'items $name {
            type Item = &'items $item;
            type IntoIter = std::slice::Iter<'items, $item>;

            fn into_iter(self) -> Self::IntoIter {
                self.0.iter()
            }
        }

        impl FromIterator<$item> for $name {
            fn from_iter<Source: IntoIterator<Item = $item>>(source: Source) -> Self {
                Self(source.into_iter().collect())
            }
        }
    };
}

pub(crate) use collection;
pub(crate) use string_newtype;

impl RepoPath {
    /// Append one directory or file name to this path.
    ///
    /// # Errors
    ///
    /// Returns a [`ValueError`] when `segment` is not a valid name.
    pub fn join(&self, segment: &str) -> Result<Self, ValueError> {
        validate_name(segment)?;
        Self::new(format!("{}/{segment}", self.0))
    }
}

impl RepoPath {
    /// Whether this path is `parent` or lies below it, compared by whole segments.
    #[must_use]
    pub fn is_within(&self, parent: &Self) -> bool {
        let below = self.0.strip_prefix(parent.as_str());
        below.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// The `hosts` directory that holds the user stacks.
    #[must_use]
    pub fn hosts_root() -> Self {
        Self("hosts".to_owned())
    }

    /// The reserved `aegis` directory that holds Aegis's own stacks.
    #[must_use]
    pub fn reserved_root() -> Self {
        Self("aegis".to_owned())
    }

    /// The path of an entry `name` read from a directory listing or fixed by the layout. Unlike
    /// [`RepoPath::join`] it does not judge the name, so a badly named directory can still be
    /// reported.
    #[must_use]
    pub fn listed(&self, name: &str) -> Self {
        Self(format!("{}/{name}", self.0))
    }

    /// The path of `relative` inside this directory, with `.` segments dropped.
    ///
    /// # Errors
    ///
    /// Returns a [`ValueError`] when the joined path is not a valid [`RepoPath`].
    pub fn within(&self, relative: &Self) -> Result<Self, ValueError> {
        let kept = relative
            .as_str()
            .split('/')
            .filter(|segment| !matches!(*segment, "" | "."));
        let joined = kept.fold(self.0.clone(), |path, segment| format!("{path}/{segment}"));
        Self::new(joined)
    }
}

impl DeclaredPath {
    /// The path as a [`RepoPath`], or `None` when it is absolute or climbs out with `..`.
    #[must_use]
    pub fn inside_stack(&self) -> Option<RepoPath> {
        RepoPath::new(self.as_str()).ok()
    }
}

/// Whether `needle` occurs in `line` with no path or name character on either side.
fn holds_token(line: &str, needle: &str) -> bool {
    let joins = |character: Option<char>| {
        character.is_some_and(|found| is_name_char(found) || found == '/')
    };
    line.match_indices(needle).any(|(start, found)| {
        let before = line.get(..start).and_then(|head| head.chars().next_back());
        let after = line.get(start.saturating_add(found.len())..);
        !joins(before) && !joins(after.and_then(|tail| tail.chars().next()))
    })
}

/// A 1-based line number in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Line(NonZeroUsize);

impl Line {
    /// The line `number`, counting from 1, or `None` for zero.
    #[must_use]
    pub fn new(number: usize) -> Option<Self> {
        NonZeroUsize::new(number).map(Self)
    }

    /// The best line of `text` for `needle`: the first list item (`- ...`) that holds it as a
    /// whole token, else the first line that does, else `None`. It is a guess, not a parse.
    #[must_use]
    pub fn locating(text: &str, needle: &str) -> Option<Self> {
        let holds = |line: &&str| holds_token(line, needle);
        let item = text
            .lines()
            .position(|line| line.trim_start().starts_with("- ") && holds(&line));
        let index = item.or_else(|| text.lines().position(|line| holds(&line)))?;
        Self::new(index.saturating_add(1))
    }
}

impl fmt::Display for Line {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// Where a value was written in a file, when that is known. It is never part of equality, so a
/// value read from a file equals the same value built in code.
#[derive(Debug, Clone, Copy, Default)]
pub struct Place(Option<Line>);

impl Place {
    /// A value written at `line`, or nowhere known when `line` is `None`.
    #[must_use]
    pub const fn new(line: Option<Line>) -> Self {
        Self(line)
    }

    /// The line, when it is known.
    #[must_use]
    pub const fn line(self) -> Option<Line> {
        self.0
    }
}

impl PartialEq for Place {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for Place {}

/// A key for a message: bare when it can be, else quoted with Rust's debug escapes, so a key
/// with a newline or an escape sequence cannot reshape the key path that names it.
fn written_key(name: &str) -> String {
    let bare = |character: char| character.is_ascii_alphanumeric() || "_-".contains(character);
    if name.chars().all(bare) {
        return name.to_owned();
    }
    format!("\"{}\"", name.escape_debug())
}

/// The dotted path of a key from the top of a file, such as `nodes.sharefile.join[0]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPath(String);

impl KeyPath {
    /// The top of the file.
    #[must_use]
    pub const fn root() -> Self {
        Self(String::new())
    }

    /// The key `name` of the table or inline table at this path.
    #[must_use]
    pub fn key(&self, name: &str) -> Self {
        let name = written_key(name);
        let parts = [self.0.as_str(), name.as_str()].into_iter();
        Self(
            parts
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("."),
        )
    }

    /// The element at `position`, counting from 0, of the array at this path.
    #[must_use]
    pub fn index(&self, position: usize) -> Self {
        Self(format!("{}[{position}]", self.0))
    }
}

impl fmt::Display for KeyPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A non-zero TCP port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Port(NonZeroU16);

impl Port {
    /// Wrap `value`.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::ZeroPort`] when `value` is zero.
    pub fn new(value: u16) -> Result<Self, ValueError> {
        NonZeroU16::new(value).map(Self).ok_or(ValueError::ZeroPort)
    }

    /// The port number.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0.get()
    }
}

impl fmt::Display for Port {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cidr_is_a_network_with_a_prefix_and_no_host_bits() {
        let good = [
            "192.168.1.0/24",
            "10.0.0.0/8",
            "fd00::/8",
            "1.2.3.4/32",
            "::1/128",
        ];
        assert!(good.iter().all(|text| Cidr::new(*text).is_ok()));
        let bad = [
            "",
            "10.0.0.0",
            "10.0.0.1/24",
            "10.0.0.0/33",
            "x/8",
            "10.0.0.0/x",
            "fd00::1/8",
        ];
        let refused = |text: &&str| Cidr::new(*text) == Err(ValueError::BadCidr);
        assert!(bad.iter().all(refused));
    }

    #[test]
    fn a_default_route_is_not_a_cidr_to_advertise() {
        assert_eq!(Cidr::new("0.0.0.0/0"), Err(ValueError::DefaultRoute));
        assert_eq!(Cidr::new("::/0"), Err(ValueError::DefaultRoute));
    }

    #[test]
    fn a_host_path_covers_itself_and_what_is_below_it_only() {
        let dir = HostPath::new("/srv/backup").unwrap();
        assert!(dir.covers(&HostPath::new("/srv/backup").unwrap()));
        assert!(dir.covers(&HostPath::new("/srv/backup/h/web").unwrap()));
        assert!(!dir.covers(&HostPath::new("/srv/backups").unwrap()));
        assert!(HostPath::new("/").unwrap().covers(&dir));
    }

    use super::*;

    #[test]
    fn a_route_path_is_a_literal_prefix_that_starts_with_a_slash() {
        let good = ["/", "/grafana", "/a/b-c_d.e~f"];
        assert!(good.iter().all(|path| RoutePath::new(*path).is_ok()));
    }

    #[test]
    fn a_route_path_with_a_wildcard_a_trailing_slash_or_dots_is_refused() {
        let bad = [
            "", "grafana", "/a/", "/a*", "/a//b", "/a/../b", "/a b", "/{x}", "/a/./b",
        ];
        let refused = |path: &&str| RoutePath::new(*path) == Err(ValueError::BadRoutePath);
        assert!(bad.iter().all(refused));
    }

    #[test]
    fn names_accept_compose_style_identifiers() {
        assert!(HostName::new("jao-server").is_ok());
        assert!(ServiceName::new("clip_cascade.web").is_ok());
    }

    #[test]
    fn names_reject_empty_dotfiles_and_separators() {
        assert_eq!(StackName::new(""), Err(ValueError::Empty));
        assert_eq!(StackName::new(".git"), Err(ValueError::ForbiddenChar('.')));
        assert_eq!(StackName::new("a/b"), Err(ValueError::ForbiddenChar('/')));
        assert_eq!(StackName::new("a b"), Err(ValueError::ForbiddenChar(' ')));
    }

    #[test]
    fn repo_paths_are_relative_and_stay_inside_the_root() {
        assert!(RepoPath::new("./config/app.toml").is_ok());
        assert_eq!(RepoPath::new("/etc"), Err(ValueError::NotRelative));
        assert_eq!(RepoPath::new("a/../b"), Err(ValueError::Traversal));
        assert_eq!(RepoPath::new(""), Err(ValueError::Empty));
    }

    #[test]
    fn paths_reject_the_home_directory() {
        assert_eq!(RepoPath::new("~/x"), Err(ValueError::HomeRelative));
        assert_eq!(HostPath::new("~"), Err(ValueError::NotAbsolute));
        assert!(DeclaredPath::new("~/x").unwrap().inside_stack().is_none());
    }

    #[test]
    fn paths_reject_interpolation() {
        assert_eq!(
            HostPath::new("/srv/${DIR}/x"),
            Err(ValueError::Interpolation)
        );
        assert_eq!(RepoPath::new("./$DIR"), Err(ValueError::Interpolation));
        assert_eq!(
            ContainerPath::new("/data/$X"),
            Err(ValueError::Interpolation)
        );
    }

    #[test]
    fn host_paths_must_be_absolute() {
        assert!(HostPath::new("/srv/data").is_ok());
        assert_eq!(HostPath::new("data"), Err(ValueError::NotAbsolute));
        assert_eq!(HostPath::new("/srv/../etc"), Err(ValueError::Traversal));
    }

    #[test]
    fn join_appends_a_valid_segment_only() {
        let root = RepoPath::new("hosts").unwrap();
        assert_eq!(root.join("jao").unwrap().as_str(), "hosts/jao");
        assert_eq!(root.join("a/b"), Err(ValueError::ForbiddenChar('/')));
    }

    #[test]
    fn tags_need_the_tag_prefix_and_a_name() {
        assert!(TailnetTag::new("tag:aegis-agent").is_ok());
        assert_eq!(TailnetTag::new("aegis"), Err(ValueError::BadTag));
        assert_eq!(TailnetTag::new("tag:"), Err(ValueError::BadTag));
    }

    #[test]
    fn collections_keep_order_and_report_their_size() {
        let names = ["a", "b"].map(|name| VolumeName::new(name).unwrap());
        let volumes: crate::Volumes = names.into_iter().collect();
        assert_eq!(volumes.len(), 2);
        assert!(!volumes.is_empty());
        assert!(crate::Volumes::default().is_empty());
        let listed: Vec<&str> = volumes.iter().map(VolumeName::as_str).collect();
        assert_eq!(listed, ["a", "b"]);
        assert_eq!(volumes.as_slice().len(), 2);
    }

    #[test]
    fn a_secret_never_shows_in_debug_or_display() {
        let secret = Secret::new("DB_PASSWORD=hunter2");
        assert!(!format!("{secret:?}").contains("hunter2"));
        assert!(!format!("{secret}").contains("hunter2"));
        assert_eq!(secret.expose(), "DB_PASSWORD=hunter2");
    }

    #[test]
    fn redacting_hides_the_whole_secret_and_each_dotenv_value() {
        let secret = Secret::new("A=\"one\"\nB=two\n");
        let text = "failed: A=one B=two and \"one\" three";
        let clean = secret.redact(text);
        assert!(!clean.contains("one") && !clean.contains("two"), "{clean}");
        assert!(clean.contains("three"));
    }

    #[test]
    fn within_joins_and_drops_dot_segments() {
        let stack = RepoPath::new("hosts/h/s").unwrap();
        let rel = |text| RepoPath::new(text).unwrap();
        assert_eq!(
            stack.within(&rel("./a/./b")).unwrap().as_str(),
            "hosts/h/s/a/b"
        );
        assert_eq!(stack.within(&rel(".")).unwrap().as_str(), "hosts/h/s");
    }

    #[test]
    fn declared_paths_may_escape_but_report_it() {
        assert!(DeclaredPath::new("./app").unwrap().inside_stack().is_some());
        assert!(
            DeclaredPath::new("../app")
                .unwrap()
                .inside_stack()
                .is_none()
        );
        assert!(DeclaredPath::new("/abs").unwrap().inside_stack().is_none());
        assert_eq!(DeclaredPath::new(""), Err(ValueError::Empty));
        assert_eq!(DeclaredPath::new("$X"), Err(ValueError::Interpolation));
    }

    #[test]
    fn lines_count_from_one_and_find_the_first_match() {
        assert_eq!(Line::locating("a\nb\nb", "b"), Line::new(2));
        assert_eq!(
            Line::locating("x: ./data.env\n- .env\n", ".env"),
            Line::new(2)
        );
        let shared = "postgres:\n  image: postgres:16\n  volumes:\n    - postgres:/data\n";
        assert_eq!(Line::locating(shared, "postgres"), Line::new(4));
        assert_eq!(Line::locating("a", "z"), None);
        assert_eq!(Line::new(0), None);
    }

    #[test]
    fn a_place_never_changes_equality() {
        assert_eq!(Place::new(Line::new(3)), Place::new(None));
        assert_eq!(Place::new(Line::new(3)).line(), Line::new(3));
    }

    #[test]
    fn a_key_path_names_keys_and_elements_from_the_top() {
        let path = KeyPath::root().key("nodes").key("web").key("join").index(1);
        assert_eq!(path.to_string(), "nodes.web.join[1]");
        assert_eq!(KeyPath::root().key("tags").to_string(), "tags");
        assert_eq!(KeyPath::root().to_string(), "");
        let odd = KeyPath::root().key("nodes").key("a.b\n\u{1b}[31m");
        assert_eq!(odd.to_string(), "nodes.\"a.b\\n\\u{1b}[31m\"");
    }

    #[test]
    fn ports_reject_zero() {
        assert_eq!(Port::new(0), Err(ValueError::ZeroPort));
        assert_eq!(Port::new(8080).unwrap().get(), 8080);
    }
}
