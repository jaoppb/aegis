//! The `sops` metadata of a file, read into validated values.

use serde_norway::Value;

use crate::engine::error::Error;
use crate::engine::mac::Coverage;
use crate::engine::selection::{Pattern, Selection};

/// The age-wrapped copies of one key group's share, ASCII armored.
#[derive(Debug)]
pub(super) struct KeyGroup(Vec<String>);

impl KeyGroup {
    pub(super) fn wrapped(&self) -> &[String] {
        &self.0
    }
}

/// The key groups and how many of them are needed.
#[derive(Debug)]
pub(super) struct KeyGroups {
    groups: Vec<KeyGroup>,
    threshold: usize,
}

impl KeyGroups {
    pub(super) fn groups(&self) -> &[KeyGroup] {
        &self.groups
    }

    pub(super) const fn threshold(&self) -> usize {
        self.threshold
    }
}

/// The sealed MAC and the `lastmodified` text that is its additional data.
#[derive(Debug)]
pub(super) struct SealedMac {
    mac: String,
    lastmodified: String,
}

impl SealedMac {
    pub(super) fn mac(&self) -> &str {
        &self.mac
    }

    pub(super) fn lastmodified(&self) -> &str {
        &self.lastmodified
    }
}

/// The metadata of a file.
#[derive(Debug)]
pub(super) struct Metadata {
    keys: KeyGroups,
    seal: SealedMac,
    selection: Selection,
    coverage: Coverage,
}

/// The text of the scalar at `name`; dotenv and INI metadata is all text.
fn text(sops: &Value, name: &str) -> Option<String> {
    match sops.get(name)? {
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn required(sops: &Value, name: &str) -> Result<String, Error> {
    text(sops, name).ok_or(Error::Malformed)
}

/// The `enc` of every entry of an `age` list.
fn age_entries(holder: &Value) -> Result<KeyGroup, Error> {
    let entries = holder.get("age").and_then(Value::as_sequence);
    let entries = entries.ok_or(Error::Malformed)?;
    let wrapped = entries.iter().map(|entry| required(entry, "enc"));
    wrapped.collect::<Result<_, _>>().map(KeyGroup)
}

/// `key_groups` when present and not empty, else the one group of the top-level `age` list.
fn groups(sops: &Value) -> Result<Vec<KeyGroup>, Error> {
    let listed = sops.get("key_groups").and_then(Value::as_sequence);
    listed.filter(|list| !list.is_empty()).map_or_else(
        || age_entries(sops).map(|group| vec![group]),
        |list| list.iter().map(age_entries).collect(),
    )
}

fn key_groups(sops: &Value) -> Result<KeyGroups, Error> {
    let groups = groups(sops)?;
    let stated = text(sops, "shamir_threshold");
    let stated = stated.map(|number| number.parse::<usize>());
    let stated = stated.transpose().map_err(|_| Error::Malformed)?;
    let threshold = stated.filter(|count| *count > 0).unwrap_or(groups.len());
    Ok(KeyGroups { groups, threshold })
}

fn pattern(sops: &Value, base: &str) -> Result<Pattern, Error> {
    let suffix = text(sops, &format!("{base}_suffix"));
    Pattern::new(suffix, text(sops, &format!("{base}_regex")))
}

/// Comment-based selection is not supported: such a file is refused.
fn selection(sops: &Value) -> Result<Selection, Error> {
    let comment_rules = ["unencrypted_comment_regex", "encrypted_comment_regex"];
    let used = comment_rules
        .iter()
        .any(|name| text(sops, name).is_some_and(|rule| !rule.is_empty()));
    (!used).then_some(()).ok_or(Error::Malformed)?;
    Ok(Selection::new(
        pattern(sops, "unencrypted")?,
        pattern(sops, "encrypted")?,
    ))
}

fn coverage(sops: &Value) -> Coverage {
    let only = text(sops, "mac_only_encrypted");
    match only.as_deref() {
        Some("true" | "True") => Coverage::EncryptedOnly,
        _ => Coverage::All,
    }
}

impl Metadata {
    /// The metadata in the mapping `sops`.
    pub(super) fn read(sops: &Value) -> Result<Self, Error> {
        let seal = SealedMac {
            mac: required(sops, "mac")?,
            lastmodified: required(sops, "lastmodified")?,
        };
        Ok(Self {
            keys: key_groups(sops)?,
            seal,
            selection: selection(sops)?,
            coverage: coverage(sops),
        })
    }

    pub(super) const fn keys(&self) -> &KeyGroups {
        &self.keys
    }

    pub(super) const fn coverage(&self) -> Coverage {
        self.coverage
    }

    /// The parts that outlive key recovery.
    pub(super) fn into_checks(self) -> Checks {
        Checks {
            selection: self.selection,
            seal: self.seal,
        }
    }
}

/// What decryption checks values against once the data key is known.
#[derive(Debug)]
pub(super) struct Checks {
    selection: Selection,
    seal: SealedMac,
}

impl Checks {
    pub(super) const fn selection(&self) -> &Selection {
        &self.selection
    }

    pub(super) const fn seal(&self) -> &SealedMac {
        &self.seal
    }
}
