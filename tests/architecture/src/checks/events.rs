//! The event port carries no free text: every field of a type in `application`'s `events` module is
//! an identifier, a count or a closed kind, so no event can hold a secret.

use std::path::Path;

use syn::{Fields, Item, Type};

use crate::violation::{Location, Rule, Violation};
use crate::workspace::{SourceFile, Workspace};

/// The file the rule reads.
pub const EVENTS_FILE: &str = "crates/application/src/events.rs";

/// The types an event field may have, compared by their last path segment.
pub const ALLOWED: [&str; 25] = [
    "HostName",
    "StackName",
    "RepoPath",
    "CommitSha",
    "ProjectName",
    "NodeLabel",
    "Count",
    "TombstoneError",
    "Written",
    "Joined",
    "SweepSkip",
    "PurgeKind",
    "ReconcileEvent",
    "LookEvent",
    "InstallEvent",
    "RenderEvent",
    "RecordKind",
    "SyncEvent",
    "SkipKind",
    "FailureKind",
    "ApprovalEvent",
    "Approval",
    "TailnetEvent",
    "TailnetCause",
    "UpdateEvent",
];

/// The type that wraps the one primitive an event holds.
const COUNT: &str = "Count";

/// Rejects a field of the event port whose type is outside [`ALLOWED`].
#[must_use]
pub fn check(workspace: &Workspace) -> Vec<Violation> {
    let events = workspace
        .sources()
        .iter()
        .filter(|source| source.path() == Path::new(EVENTS_FILE));
    events.flat_map(violations_in).collect()
}

fn violations_in(source: &SourceFile) -> Vec<Violation> {
    let items = source.syntax().items.iter();
    items
        .flat_map(owned_fields)
        .filter(|field| !is_allowed(field))
        .map(|field| violation(source, &field))
        .collect()
}

/// A field type and the type or variant that owns it.
struct Owned<'item> {
    owner: String,
    field_type: &'item Type,
    line: usize,
}

fn owned_fields(item: &Item) -> Vec<Owned<'_>> {
    match item {
        Item::Struct(declared) => fields_of(&declared.ident, &declared.fields),
        Item::Enum(declared) => declared
            .variants
            .iter()
            .flat_map(|variant| fields_of(&declared.ident, &variant.fields))
            .collect(),
        _ => Vec::new(),
    }
}

fn fields_of<'item>(owner: &syn::Ident, fields: &'item Fields) -> Vec<Owned<'item>> {
    fields
        .iter()
        .map(|field| Owned {
            owner: owner.to_string(),
            field_type: &field.ty,
            line: owner.span().start().line,
        })
        .collect()
}

fn is_allowed(field: &Owned<'_>) -> bool {
    let Some(name) = last_segment(field.field_type) else {
        return false;
    };
    ALLOWED.contains(&name.as_str()) || (field.owner == COUNT && name == "usize")
}

fn last_segment(field_type: &Type) -> Option<String> {
    match field_type {
        Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string()),
        _ => None,
    }
}

fn violation(source: &SourceFile, field: &Owned<'_>) -> Violation {
    let location = Location::new(source.path(), field.line);
    let message = format!(
        "a field of {} is not an identifier, a count or a closed kind; an event carries no free text",
        field.owner
    );
    Violation::new(Rule::EventField, location, message)
}
