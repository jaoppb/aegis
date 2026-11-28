//! Reads an `aegis.toml`, rejecting every key outside the schema.

use std::collections::BTreeMap;

use aegis_application::ParseError;
use aegis_domain::{
    Line, NodeLabel, PathHandling, Port, Route, RoutePath, Routes, ServiceName, ServiceNames,
    StackPolicy, StackState, TailnetNode, TailnetNodes, TailnetTag, TailnetTags, UpdatePolicy,
    ValueError,
};
use serde::Deserialize;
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
    tags: Option<Vec<String>>,
    nodes: Option<BTreeMap<String, RawNode>>,
    lifecycle: Option<RawLifecycle>,
    updates: Option<RawUpdates>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNode {
    tags: Option<Vec<String>>,
    routes: Option<Vec<RawRoute>>,
    join: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRoute {
    path: Option<String>,
    service: String,
    port: u16,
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
    let raw = RawPolicy::deserialize(Deserializer::from(document))
        .map_err(|error| located(text, &error))?;
    policy(raw).map_err(|error| invalid(&error))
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

/// The 1-based line of a byte offset.
fn line_at(text: &str, offset: usize) -> Option<Line> {
    let head = text.get(..offset)?;
    Line::new(head.matches('\n').count().saturating_add(1))
}

fn invalid(reason: &impl ToString) -> ParseError {
    ParseError::Invalid(reason.to_string())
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

fn policy(raw: RawPolicy) -> Result<StackPolicy, ValueError> {
    let tags = tag_list(raw.tags.unwrap_or_default())?;
    let state = raw.lifecycle.and_then(|lifecycle| lifecycle.state);
    let update = raw.updates.and_then(|updates| updates.policy);
    let nodes = raw.nodes.unwrap_or_default().into_iter();
    let nodes = nodes
        .map(|(hostname, node)| tailnet_node(&hostname, node))
        .collect::<Result<TailnetNodes, _>>()?;
    let policy = StackPolicy::new(nodes, tags, state.map_or(StackState::Active, self::state));
    Ok(policy.with_update(update.map_or(UpdatePolicy::Manual, self::update)))
}

fn tag_list(names: Vec<String>) -> Result<TailnetTags, ValueError> {
    names.into_iter().map(TailnetTag::new).collect()
}

fn tailnet_node(hostname: &str, raw: RawNode) -> Result<TailnetNode, ValueError> {
    let routes = raw.routes.unwrap_or_default().into_iter();
    let routes = routes.map(route).collect::<Result<Routes, _>>()?;
    let join = raw.join.unwrap_or_default().into_iter();
    let join = join
        .map(ServiceName::new)
        .collect::<Result<ServiceNames, _>>()?;
    let node = TailnetNode::new(NodeLabel::new(hostname)?);
    let node = node.with_routes(routes).with_join(join);
    match raw.tags {
        Some(names) => Ok(node.with_tags(tag_list(names)?)),
        None => Ok(node),
    }
}

fn route(raw: RawRoute) -> Result<Route, ValueError> {
    let path = RoutePath::new(raw.path.unwrap_or_else(|| "/".to_owned()))?;
    let route = Route::new(path, ServiceName::new(raw.service)?, Port::new(raw.port)?);
    let handling = match raw.strip_prefix {
        Some(true) => PathHandling::Strip,
        Some(false) | None => PathHandling::Keep,
    };
    Ok(route.with_handling(handling))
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
