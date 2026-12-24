//! Recognises SOPS-encrypted files by their metadata. It checks the format and never decrypts.

use aegis_application::EncryptionCheck;
use aegis_domain::RepoPath;
use serde_norway::Value;

mod policy;

use policy::{Entry, Policy, is_sealed_text};

pub use aegis_sops::Format as Layout;

fn has_key(mapping: &Value, key: &str) -> bool {
    mapping.get(key).is_some()
}

/// Walks the leaves of a YAML or JSON document, outside its `sops` mapping.
struct Walker<'doc> {
    policy: &'doc Policy,
    path: Vec<&'doc str>,
}

impl<'doc> Walker<'doc> {
    fn sealed(&mut self, value: &'doc Value) -> bool {
        match value {
            Value::Mapping(mapping) => mapping.iter().all(|(key, child)| self.entry(key, child)),
            Value::Sequence(items) => items.iter().all(|item| self.sealed(item)),
            Value::String(text) => !self.policy.requires(&self.path) || is_sealed_text(text),
            _ => !self.policy.requires(&self.path),
        }
    }

    fn entry(&mut self, key: &'doc Value, child: &'doc Value) -> bool {
        self.path.push(key.as_str().unwrap_or_default());
        let sealed = self.sealed(child);
        self.path.pop();
        sealed
    }
}

fn metadata(sops: &Value, name: &str) -> Option<String> {
    sops.get(name)?.as_str().map(str::to_owned)
}

/// YAML and JSON: a top-level `sops` mapping holding the `mac` and `version`, and every other
/// leaf an `ENC[...]` value unless the metadata frees it.
fn structured(text: &str) -> bool {
    let Ok(document) = serde_norway::from_str::<Value>(text) else {
        return false;
    };
    let Some(sops) = document.get("sops") else {
        return false;
    };
    if !(has_key(sops, "mac") && has_key(sops, "version")) {
        return false;
    }
    let Some(policy) = Policy::read(|name| metadata(sops, name)) else {
        return false;
    };
    let Some(top) = document.as_mapping() else {
        return false;
    };
    let mut walker = Walker {
        policy: &policy,
        path: Vec::new(),
    };
    top.iter()
        .filter(|(key, _)| key.as_str() != Some("sops"))
        .all(|(key, child)| walker.entry(key, child))
}

fn data_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with(';'))
}

fn has_all(entries: &[Entry<'_>], names: [&str; 2]) -> bool {
    names
        .iter()
        .all(|name| entries.iter().any(|entry| entry.key() == *name))
}

fn all_sealed(data: &[Entry<'_>], meta: &[Entry<'_>], prefix: &str) -> bool {
    let Some(policy) = Policy::from_entries(meta, prefix) else {
        return false;
    };
    data.iter().all(|entry| entry.is_sealed(&policy))
}

/// The section of an INI file an entry sits in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Sops,
    Data,
}

/// An INI entry and its section.
struct Located<'text> {
    section: Section,
    entry: Entry<'text>,
}

/// The entry of `line`, or `None` for a section header, which also moves `current`.
fn locate<'text>(current: &mut Section, line: &'text str) -> Option<Located<'text>> {
    let header = line.starts_with('[');
    *current = match (header, line == "[sops]") {
        (true, true) => Section::Sops,
        (true, false) => Section::Data,
        (false, _) => *current,
    };
    (!header).then(|| Located {
        section: *current,
        entry: Entry::parse(line),
    })
}

/// INI: a `[sops]` section that holds the `mac` and the `version`, and every value of the other
/// sections an `ENC[...]` value unless the metadata frees its key.
fn ini(text: &str) -> bool {
    let located: Vec<Located<'_>> = data_lines(text)
        .scan(Section::Data, |current, line| Some(locate(current, line)))
        .flatten()
        .collect();
    let meta: Vec<Entry<'_>> = located
        .iter()
        .filter(|item| item.section == Section::Sops)
        .map(|item| item.entry)
        .collect();
    let data: Vec<Entry<'_>> = located
        .iter()
        .filter(|item| item.section == Section::Data)
        .map(|item| item.entry)
        .collect();
    has_all(&meta, ["mac", "version"]) && all_sealed(&data, &meta, "")
}

/// Dotenv: `sops_mac=` and `sops_version=` entries, and every other entry an `ENC[...]` value
/// unless the metadata frees its key.
fn dotenv(text: &str) -> bool {
    let (meta, data): (Vec<Entry<'_>>, Vec<Entry<'_>>) = data_lines(text)
        .map(Entry::parse)
        .partition(|entry| entry.key().to_ascii_lowercase().starts_with("sops_"));
    has_all(&meta, ["sops_mac", "sops_version"]) && all_sealed(&data, &meta, "sops_")
}

/// The [`EncryptionCheck`] for SOPS files.
#[derive(Debug, Clone, Copy, Default)]
pub struct SopsCheck;

impl EncryptionCheck for SopsCheck {
    fn is_encrypted(&self, file: &RepoPath, text: &str) -> bool {
        match Layout::for_file(file.as_str()) {
            Layout::Json | Layout::Yaml | Layout::Binary => structured(text),
            Layout::Ini => ini(text),
            Layout::Dotenv => dotenv(text) || structured(text),
        }
    }
}
