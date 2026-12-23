//! Every route of the controller API is in the `OpenAPI` document, with the tags of the group it is
//! registered in.
//!
//! axum cannot list a router's routes, so this reads each `.route(<PATH>, <method>(..))` under
//! `crates/adapters/src/api` (the agent's own API is not documented) and looks the path and the
//! method up in `docs/openapi/controller-v1.json`. The tags a route must carry come from the group
//! (`tagged`, `operators`, `either` of `Routes`, or the webhook listener) its router is built in,
//! which [`GROUPS`] names by file and function.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;
use syn::visit::Visit;
use syn::{Expr, ExprMethodCall, ImplItemFn, ItemFn, ItemMod, Lit};

use crate::violation::{Location, Rule, Violation};
use crate::workspace::{SourceFile, Workspace, is_test_module};

/// Where the routes of the controller API are registered.
const ROUTES_ROOT: &str = "crates/adapters/src/api";
/// Where the path constants are declared.
const PATHS_ROOT: &str = "crates/api/src";
/// What the document does not describe: what the agent serves on its own, and the dashboard shell,
/// the static files of the web app, which are no part of `/v1`.
const UNDOCUMENTED: [&str; 3] = [
    "crates/adapters/src/api/agent/",
    "restoring.rs",
    "crates/adapters/src/api/shell/",
];
/// The methods a route registers.
const METHODS: [&str; 5] = ["get", "put", "post", "delete", "patch"];

/// The tags of the routes a function registers: its file, the function (empty for any) and the
/// tags, in the order of the document.
const GROUPS: [(&str, &str, &[&str]); 12] = [
    ("server.rs", "router", &["agent", "operator"]),
    ("controller/mod.rs", "report_routes", &["agent"]),
    ("controller/mod.rs", "read_routes", &["agent", "operator"]),
    ("enroll.rs", "", &["agent"]),
    ("nodes.rs", "", &["agent"]),
    ("controller/sync.rs", "", &["operator"]),
    ("controller/updates.rs", "", &["operator"]),
    ("controller/restore.rs", "", &["operator"]),
    ("controller/diff.rs", "", &["operator"]),
    ("controller/markers.rs", "", &["operator"]),
    ("controller/events.rs", "", &["operator"]),
    ("controller/stream.rs", "", &["operator"]),
];
/// The routes of the webhook listener.
const WEBHOOK_FILE: &str = "controller/webhook.rs";
const WEBHOOK_TAGS: &[&str] = &["webhook"];

/// A route as the source registers it.
struct Registered {
    line: usize,
    function: String,
    path: String,
    method: String,
}

/// Collects the `.route(PATH, method(..))` calls outside test modules, with their function.
#[derive(Default)]
struct Finder {
    function: String,
    found: Vec<Registered>,
}

impl Finder {
    fn within(&mut self, name: String, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.function, name);
        visit(self);
        self.function = outer;
    }
}

impl<'ast> Visit<'ast> for Finder {
    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        (!is_test_module(item)).then(|| syn::visit::visit_item_mod(self, item));
    }

    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        let name = item.sig.ident.to_string();
        self.within(name, |finder| syn::visit::visit_item_fn(finder, item));
    }

    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        let name = item.sig.ident.to_string();
        self.within(name, |finder| syn::visit::visit_impl_item_fn(finder, item));
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        let route = registered(call, &self.function);
        self.found.extend(route);
        syn::visit::visit_expr_method_call(self, call);
    }
}

fn last_ident(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Path(path) => path.path.get_ident().map(ToString::to_string),
        Expr::Call(call) => last_ident(&call.func),
        _ => None,
    }
}

fn literal(expr: &Expr) -> Option<String> {
    let Expr::Lit(lit) = expr else {
        return None;
    };
    match &lit.lit {
        Lit::Str(text) => Some(text.value()),
        _ => None,
    }
}

/// The route `call` registers, when it is `.route(PATH, method(..))`.
fn registered(call: &ExprMethodCall, function: &str) -> Option<Registered> {
    if call.method != "route" || call.args.len() != 2 {
        return None;
    }
    let mut arguments = call.args.iter();
    let path = arguments.next()?;
    let method = last_ident(arguments.next()?)?;
    METHODS.contains(&method.as_str()).then_some(())?;
    let named = literal(path).or_else(|| last_ident(path))?;
    Some(Registered {
        line: call.method.span().start().line,
        function: function.to_owned(),
        path: named,
        method,
    })
}

/// The `const NAME: &str = "..."` items of the `api` crate, by name.
fn path_constants(workspace: &Workspace) -> BTreeMap<String, String> {
    let sources = workspace.sources().iter();
    let wire = sources.filter(|source| source.path().starts_with(PATHS_ROOT));
    let mut constants = BTreeMap::new();
    wire.for_each(|source| declare_constants(source, &mut constants));
    constants
}

fn declare_constants(source: &SourceFile, constants: &mut BTreeMap<String, String>) {
    let items = source.syntax().items.iter();
    let declared = items.filter_map(|item| match item {
        syn::Item::Const(declared) => Some(declared),
        _ => None,
    });
    for each in declared {
        let text = literal(&each.expr);
        constants.extend(text.map(|value| (each.ident.to_string(), value)));
    }
}

/// The tags the routes of `function` in `file` must carry, when a group names them.
fn expected_tags(file: &str, function: &str) -> Option<&'static [&'static str]> {
    if file == WEBHOOK_FILE {
        return Some(WEBHOOK_TAGS);
    }
    let group = |(name, within, _): &&(&str, &str, &[&str])| {
        *name == file && (within.is_empty() || *within == function)
    };
    GROUPS.iter().find(group).map(|(_, _, tags)| *tags)
}

fn is_documented(source: &SourceFile) -> bool {
    let path = source.path();
    let in_api = path.starts_with(ROUTES_ROOT);
    let text = path.to_string_lossy();
    in_api && !UNDOCUMENTED.iter().any(|skipped| text.contains(skipped))
}

fn routes_of(source: &SourceFile) -> Vec<Registered> {
    let mut finder = Finder::default();
    finder.visit_file(source.syntax());
    finder.found
}

/// The tags of the operation of `method` on `path`, or `None` when the document lacks it.
fn tags_in(document: &Value, path: &str, method: &str) -> Option<Vec<String>> {
    let operation = document.get("paths")?.get(path)?.get(method)?;
    let tags = operation.get("tags")?.as_array()?;
    Some(
        tags.iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    )
}

fn violation(source: &SourceFile, route: &Registered, message: &str) -> Violation {
    let location = Location::new(source.path(), route.line);
    Violation::new(Rule::OpenapiRoute, location, message)
}

/// The tags the group of `route` gives it, or why none is declared.
fn wanted_tags(source: &SourceFile, route: &Registered) -> Result<&'static [&'static str], String> {
    let path = source.path();
    let relative = path
        .strip_prefix(ROUTES_ROOT)
        .unwrap_or_else(|_| Path::new(""));
    let file = relative.to_string_lossy();
    expected_tags(&file, &route.function).ok_or_else(|| {
        format!(
            "no tags are declared for the routes of `{}` in {file}; add its group to GROUPS",
            route.function
        )
    })
}

/// What is wrong with `route` in `document`, when something is.
fn problem_in(document: &Value, source: &SourceFile, route: &Registered) -> Option<String> {
    let verb = route.method.to_uppercase();
    let Some(tags) = tags_in(document, &route.path, &route.method) else {
        return Some(format!(
            "{verb} {} is not in the `OpenAPI` document",
            route.path
        ));
    };
    let wanted = match wanted_tags(source, route) {
        Ok(wanted) => wanted,
        Err(message) => return Some(message),
    };
    let same = tags.iter().map(String::as_str).eq(wanted.iter().copied());
    (!same).then(|| {
        format!(
            "{verb} {} is tagged {tags:?}, its group is {wanted:?}",
            route.path
        )
    })
}

fn problem_with(
    document: Option<&Value>,
    source: &SourceFile,
    route: &Registered,
) -> Option<String> {
    let Some(document) = document else {
        return Some("docs/openapi/controller-v1.json is missing; run `just openapi`".to_owned());
    };
    problem_in(document, source, route)
}

fn resolved(route: Registered, constants: &BTreeMap<String, String>) -> Registered {
    let path = constants.get(&route.path).cloned().unwrap_or(route.path);
    Registered { path, ..route }
}

fn violations_in(
    source: &SourceFile,
    workspace: &Workspace,
    constants: &BTreeMap<String, String>,
) -> Vec<Violation> {
    let routes = routes_of(source)
        .into_iter()
        .map(|route| resolved(route, constants));
    routes
        .filter_map(|route| {
            let found = problem_with(workspace.openapi(), source, &route);
            found.map(|message| violation(source, &route, &message))
        })
        .collect()
}

/// Rejects a documented route that the `OpenAPI` document lacks or tags with another group.
#[must_use]
pub fn check(workspace: &Workspace) -> Vec<Violation> {
    let constants = path_constants(workspace);
    let sources = workspace
        .sources()
        .iter()
        .filter(|source| is_documented(source));
    sources
        .flat_map(|source| violations_in(source, workspace, &constants))
        .collect()
}
