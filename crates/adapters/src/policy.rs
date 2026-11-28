//! Reads an `aegis.toml`, rejecting every key outside the schema.

use std::collections::BTreeMap;

use aegis_application::ParseError;
use aegis_domain::{
    Line, NodeLabel, PathHandling, Port, Route, RoutePath, Routes, ServiceName, ServiceNames,
    StackPolicy, StackState, TailnetNode, TailnetNodes, TailnetTag, TailnetTags, UpdatePolicy,
    ValueError,
};
use serde::Deserialize;
use serde_path_to_error::Segment;
use toml::Spanned;
use toml::de::{DeTable, Deserializer};

/// A key the format renamed or dropped, and what replaces it.
struct Legacy {
    old: &'static str,
    new: &'static str,
}

/// The format versions this build reads. A file without a `version` key is the first.
const SUPPORTED_VERSIONS: [u32; 1] = [1];

const EXPOSE_HINT: &str =
    "`[nodes.<hostname>]`, following docs/exposure.md#moving-from-expose-and-node";
const LEGACY_TOP: [Legacy; 5] = [
    Legacy {
        old: "tailnet_tags",
        new: "`tags`",
    },
    Legacy {
        old: "state",
        new: "`state` under `[lifecycle]`",
    },
    Legacy {
        old: "update",
        new: "`policy` under `[updates]`",
    },
    Legacy {
        old: "expose",
        new: EXPOSE_HINT,
    },
    Legacy {
        old: "node",
        new: EXPOSE_HINT,
    },
];
const LEGACY_NODE: [Legacy; 1] = [Legacy {
    old: "services",
    new: "`join`",
}];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    tags: Option<Vec<Spanned<String>>>,
    nodes: Option<BTreeMap<String, RawNode>>,
    lifecycle: Option<RawLifecycle>,
    updates: Option<RawUpdates>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNode {
    tags: Option<Vec<Spanned<String>>>,
    routes: Option<Vec<RawRoute>>,
    join: Option<Vec<Spanned<String>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRoute {
    path: Option<Spanned<String>>,
    service: Spanned<String>,
    port: Spanned<u16>,
    strip_prefix: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLifecycle {
    state: Option<RawState>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUpdates {
    policy: Option<RawUpdate>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum RawUpdate {
    Manual,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum RawState {
    Active,
    Purged,
}

/// Read `text` as a policy. The text is parsed once; a renamed key gets a hint, and any other
/// key outside the schema, at the top level, under a node or in a route, is an error.
///
/// # Errors
///
/// Returns [`ParseError::Renamed`] for a key the format renamed or dropped and
/// [`ParseError::Invalid`] or [`ParseError::InvalidAt`] for malformed TOML, an unknown key or an
/// invalid value.
pub fn parse(text: &str) -> Result<StackPolicy, ParseError> {
    let mut document = DeTable::parse(text).map_err(|error| located(text, &error))?;
    if let Some(renamed) = legacy_key(text, document.get_ref()) {
        return Err(renamed);
    }
    check_version(text, document.get_mut())?;
    let starts = node_starts(document.get_ref());
    let raw: RawPolicy = serde_path_to_error::deserialize(Deserializer::from(document))
        .map_err(|error| shaped(text, &error))?;
    Reader { text, starts }.policy(raw)
}

/// Check the optional `version` key and take it out of the table, so the strict structs never
/// see it. A missing key means version 1.
fn check_version(text: &str, top: &mut DeTable<'_>) -> Result<(), ParseError> {
    let Some((key, value)) = top.remove_entry("version") else {
        return Ok(());
    };
    let number = value.get_ref().as_integer();
    let found = number.and_then(|digits| u32::from_str_radix(digits.as_str(), digits.radix()).ok());
    if found.is_some_and(|version| SUPPORTED_VERSIONS.contains(&version)) {
        return Ok(());
    }
    let written = text.get(value.span()).unwrap_or_default().trim();
    Err(ParseError::UnsupportedVersion {
        found: written.to_owned(),
        supported: SUPPORTED_VERSIONS
            .map(|version| version.to_string())
            .join(", "),
        line: line_at(text, key.span().start),
    })
}

/// A TOML error at the line of its span, when it has one.
fn located(text: &str, error: &toml::de::Error) -> ParseError {
    let reason = error.message().to_owned();
    match error.span().and_then(|span| line_at(text, span.start)) {
        Some(line) => ParseError::InvalidAt { reason, line },
        None => ParseError::Invalid(reason),
    }
}

/// A serde error with the key path where it happened, when it has one. An unknown field is
/// blamed on the table that holds it.
fn shaped(text: &str, error: &serde_path_to_error::Error<toml::de::Error>) -> ParseError {
    let inner = error.inner();
    let reason = inner.message().to_owned();
    let mut steps = key_steps(error.path());
    if reason.starts_with("unknown field") {
        steps.pop();
    }
    let line = inner.span().and_then(|span| line_at(text, span.start));
    match (steps.pop(), line) {
        (Some(path), _) if !path.0.is_empty() => ParseError::InvalidValue {
            path: path.0,
            reason,
            line,
        },
        (_, Some(line)) => ParseError::InvalidAt { reason, line },
        _ => ParseError::Invalid(reason),
    }
}

/// Every prefix of a serde path as a key path, the whole path last. The private keys `toml`
/// uses to carry a span are skipped.
fn key_steps(path: &serde_path_to_error::Path) -> Vec<KeyPath> {
    let mut steps = vec![KeyPath::root()];
    for segment in path {
        let last = steps.last().cloned().unwrap_or_else(KeyPath::root);
        steps.push(match segment {
            Segment::Seq { index } => last.index(*index),
            Segment::Map { key } if !key.starts_with("$__serde_spanned") => last.key(key),
            Segment::Enum { variant } => last.key(variant),
            _ => last,
        });
    }
    steps
}

/// Where each node's key starts, by hostname.
fn node_starts(top: &DeTable<'_>) -> BTreeMap<String, usize> {
    let nodes = top
        .get("nodes")
        .and_then(|nodes| nodes.get_ref().as_table());
    let keys = nodes.into_iter().flat_map(|table| table.keys());
    keys.map(|key| (key.get_ref().to_string(), key.span().start))
        .collect()
}

/// The 1-based line of a byte offset.
fn line_at(text: &str, offset: usize) -> Option<Line> {
    let head = text.get(..offset)?;
    Line::new(head.matches('\n').count().saturating_add(1))
}

/// The first renamed key of the top level or of a node, as a hint.
fn legacy_key(text: &str, top: &DeTable<'_>) -> Option<ParseError> {
    renamed_in(text, top, &LEGACY_TOP).or_else(|| legacy_node_key(text, top))
}

fn legacy_node_key(text: &str, top: &DeTable<'_>) -> Option<ParseError> {
    let nodes = top.get("nodes")?.get_ref().as_table()?;
    nodes.iter().find_map(|(name, node)| {
        let renamed = renamed_in(text, node.get_ref().as_table()?, &LEGACY_NODE)?;
        Some(under_node(renamed, name.get_ref()))
    })
}

fn renamed_in(text: &str, table: &DeTable<'_>, legacy: &[Legacy]) -> Option<ParseError> {
    table.keys().find_map(|key| {
        let found = legacy
            .iter()
            .find(|item| item.old == key.get_ref().as_ref())?;
        Some(ParseError::Renamed {
            old: found.old.to_owned(),
            new: found.new.to_owned(),
            line: line_at(text, key.span().start),
        })
    })
}

/// A hint for a key of node `hostname` names its path from the top.
fn under_node(error: ParseError, hostname: &str) -> ParseError {
    match error {
        ParseError::Renamed { old, new, line } => ParseError::Renamed {
            old: format!("nodes.{hostname}.{old}"),
            new,
            line,
        },
        other => other,
    }
}

/// Where a value is: its key path and the byte offset it starts at.
struct Site {
    path: KeyPath,
    start: usize,
}

impl Site {
    fn of<T>(path: KeyPath, value: &Spanned<T>) -> Self {
        Self {
            path,
            start: value.span().start,
        }
    }
}

/// The dotted path of a key from the top of the file, such as `nodes.sharefile.join[0]`.
#[derive(Clone)]
struct KeyPath(String);

impl KeyPath {
    const fn root() -> Self {
        Self(String::new())
    }

    fn key(&self, name: &str) -> Self {
        let parts = [self.0.as_str(), name].into_iter();
        Self(
            parts
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("."),
        )
    }

    fn index(&self, position: usize) -> Self {
        Self(format!("{}[{position}]", self.0))
    }
}

/// Turns the raw structs into a policy, blaming a rejected value on its place in the text.
struct Reader<'text> {
    text: &'text str,
    starts: BTreeMap<String, usize>,
}

impl Reader<'_> {
    fn check<T>(&self, site: Site, result: Result<T, ValueError>) -> Result<T, ParseError> {
        result.map_err(|error| ParseError::InvalidValue {
            path: site.path.0,
            reason: error.to_string(),
            line: line_at(self.text, site.start),
        })
    }

    fn policy(&self, raw: RawPolicy) -> Result<StackPolicy, ParseError> {
        let root = KeyPath::root();
        let tags = self.tags(&root.key("tags"), raw.tags.unwrap_or_default())?;
        let state = raw.lifecycle.and_then(|lifecycle| lifecycle.state);
        let update = raw.updates.and_then(|updates| updates.policy);
        let nodes = raw.nodes.unwrap_or_default().into_iter();
        let nodes = nodes
            .map(|(hostname, node)| self.node(&hostname, node))
            .collect::<Result<TailnetNodes, _>>()?;
        let policy = StackPolicy::new(nodes, tags, state.map_or(StackState::Active, self::state));
        Ok(policy.with_update(update.map_or(UpdatePolicy::Manual, self::update)))
    }

    fn tags(&self, path: &KeyPath, names: Vec<Spanned<String>>) -> Result<TailnetTags, ParseError> {
        let tags = names.into_iter().enumerate();
        tags.map(|(position, name)| self.tag(path.index(position), name))
            .collect()
    }

    fn tag(&self, path: KeyPath, name: Spanned<String>) -> Result<TailnetTag, ParseError> {
        let site = Site::of(path, &name);
        self.check(site, TailnetTag::new(name.into_inner()))
    }

    fn services(
        &self,
        path: &KeyPath,
        names: Vec<Spanned<String>>,
    ) -> Result<ServiceNames, ParseError> {
        let services = names.into_iter().enumerate();
        services
            .map(|(position, name)| self.service(path.index(position), name))
            .collect()
    }

    fn service(&self, path: KeyPath, name: Spanned<String>) -> Result<ServiceName, ParseError> {
        let site = Site::of(path, &name);
        self.check(site, ServiceName::new(name.into_inner()))
    }

    fn node(&self, hostname: &str, raw: RawNode) -> Result<TailnetNode, ParseError> {
        let path = KeyPath::root().key("nodes").key(hostname);
        let site = Site {
            path: path.clone(),
            start: self.starts.get(hostname).copied().unwrap_or_default(),
        };
        let label = self.check(site, NodeLabel::new(hostname))?;
        let routes = self.routes(&path.key("routes"), raw.routes.unwrap_or_default())?;
        let join = self.services(&path.key("join"), raw.join.unwrap_or_default())?;
        let node = TailnetNode::new(label).with_routes(routes).with_join(join);
        match raw.tags {
            Some(names) => Ok(node.with_tags(self.tags(&path.key("tags"), names)?)),
            None => Ok(node),
        }
    }

    fn routes(&self, path: &KeyPath, raw: Vec<RawRoute>) -> Result<Routes, ParseError> {
        let routes = raw.into_iter().enumerate();
        routes
            .map(|(position, route)| self.route(&path.index(position), route))
            .collect()
    }

    fn route(&self, path: &KeyPath, raw: RawRoute) -> Result<Route, ParseError> {
        let route_path = match raw.path {
            Some(written) => self.route_path(path.key("path"), written)?,
            None => self.default_path(path)?,
        };
        let service = self.service(path.key("service"), raw.service)?;
        let port = Site::of(path.key("port"), &raw.port);
        let port = self.check(port, Port::new(raw.port.into_inner()))?;
        let handling = match raw.strip_prefix {
            Some(true) => PathHandling::Strip,
            Some(false) | None => PathHandling::Keep,
        };
        Ok(Route::new(route_path, service, port).with_handling(handling))
    }

    fn route_path(&self, path: KeyPath, written: Spanned<String>) -> Result<RoutePath, ParseError> {
        let site = Site::of(path, &written);
        self.check(site, RoutePath::new(written.into_inner()))
    }

    fn default_path(&self, path: &KeyPath) -> Result<RoutePath, ParseError> {
        let site = Site {
            path: path.clone(),
            start: 0,
        };
        self.check(site, RoutePath::new("/".to_owned()))
    }
}

const fn update(raw: RawUpdate) -> UpdatePolicy {
    match raw {
        RawUpdate::Manual => UpdatePolicy::Manual,
    }
}

const fn state(raw: RawState) -> StackState {
    match raw {
        RawState::Active => StackState::Active,
        RawState::Purged => StackState::Purged,
    }
}
