//! Reads an `aegis.toml`, rejecting every key outside the schema.

use std::collections::BTreeMap;

use aegis_application::ParseError;
use aegis_domain::{
    Line, NodeLabel, PathHandling, Port, Route, RoutePath, Routes, ServiceName, ServiceNames,
    StackPolicy, StackState, TailnetNode, TailnetNodes, TailnetTag, TailnetTags, UpdatePolicy,
    ValueError,
};
use serde::Deserialize;
use toml::{Table, Value};

const TOP_KEYS: [&str; 4] = ["nodes", "update", "tailnet_tags", "state"];
const NODE_KEYS: [&str; 2] = ["routes", "services"];
const ROUTE_KEYS: [&str; 4] = ["path", "service", "port", "strip_prefix"];

#[derive(Deserialize)]
struct RawPolicy {
    nodes: Option<BTreeMap<String, RawNode>>,
    update: Option<RawUpdate>,
    tailnet_tags: Option<Vec<String>>,
    state: Option<RawState>,
}

#[derive(Deserialize)]
struct RawNode {
    routes: Option<Vec<RawRoute>>,
    services: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct RawRoute {
    path: Option<String>,
    service: String,
    port: u16,
    strip_prefix: Option<bool>,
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

/// Read `text` as a policy. Unknown keys, at the top level, under a node or in a route, are an
/// error.
///
/// # Errors
///
/// Returns [`ParseError::UnknownKey`] for a key outside the schema and [`ParseError::Invalid`] for
/// malformed TOML or an invalid value.
pub fn parse(text: &str) -> Result<StackPolicy, ParseError> {
    let table: Table = text
        .parse()
        .map_err(|error: toml::de::Error| located(text, &error))?;
    if let Some(key) = unknown_key(&table) {
        return Err(ParseError::UnknownKey(key));
    }
    let raw = table
        .try_into()
        .map_err(|error: toml::de::Error| invalid(&error.message()))?;
    policy(raw).map_err(|error| invalid(&error))
}

/// A TOML error at the line of its span, when it has one.
fn located(text: &str, error: &toml::de::Error) -> ParseError {
    let reason = error.message().to_owned();
    let before = error.span().and_then(|span| text.get(..span.start));
    let line = before.and_then(|head| Line::new(head.matches('\n').count().saturating_add(1)));
    match line {
        Some(line) => ParseError::InvalidAt { reason, line },
        None => ParseError::Invalid(reason),
    }
}

fn invalid(reason: &impl ToString) -> ParseError {
    ParseError::Invalid(reason.to_string())
}

fn unknown_in(table: &Table, allowed: &[&str], prefix: &str) -> Option<String> {
    let unknown = table.keys().find(|key| !allowed.contains(&key.as_str()));
    unknown.map(|key| format!("{prefix}{key}"))
}

fn unknown_key(table: &Table) -> Option<String> {
    unknown_in(table, &TOP_KEYS, "").or_else(|| unknown_in_nodes(table))
}

/// An unknown key of a node or of one of its routes.
fn unknown_in_nodes(table: &Table) -> Option<String> {
    let nodes = table.get("nodes")?.as_table()?;
    nodes.iter().find_map(|(name, node)| {
        let node = node.as_table()?;
        let prefix = format!("nodes.{name}.");
        unknown_in(node, &NODE_KEYS, &prefix).or_else(|| unknown_in_routes(node, &prefix))
    })
}

fn unknown_in_routes(node: &Table, prefix: &str) -> Option<String> {
    let routes = node.get("routes")?.as_array()?;
    let tables = routes.iter().filter_map(Value::as_table);
    let prefix = format!("{prefix}routes.");
    tables
        .into_iter()
        .find_map(|route| unknown_in(route, &ROUTE_KEYS, &prefix))
}

fn policy(raw: RawPolicy) -> Result<StackPolicy, ValueError> {
    let tags = raw.tailnet_tags.unwrap_or_default().into_iter();
    let update = raw.update.map_or(UpdatePolicy::Manual, update);
    let tags = tags
        .map(TailnetTag::new)
        .collect::<Result<TailnetTags, _>>()?;
    let state = raw.state.map_or(StackState::Active, state);
    let nodes = raw.nodes.unwrap_or_default().into_iter();
    let nodes = nodes
        .map(|(hostname, node)| tailnet_node(&hostname, node))
        .collect::<Result<TailnetNodes, _>>()?;
    Ok(StackPolicy::new(nodes, tags, state).with_update(update))
}

fn tailnet_node(hostname: &str, raw: RawNode) -> Result<TailnetNode, ValueError> {
    let routes = raw.routes.unwrap_or_default().into_iter();
    let routes = routes.map(route).collect::<Result<Routes, _>>()?;
    let services = raw.services.unwrap_or_default().into_iter();
    let services = services
        .map(ServiceName::new)
        .collect::<Result<ServiceNames, _>>()?;
    let node = TailnetNode::new(NodeLabel::new(hostname)?);
    Ok(node.with_routes(routes).with_services(services))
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
