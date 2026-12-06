//! Which keys of a SOPS file must hold `ENC[...]` values, as the file's own metadata says.

use regex::{Regex, RegexBuilder};

/// The largest compiled regex accepted from a file's metadata, whose author is not trusted.
const REGEX_SIZE_LIMIT: usize = 1_000_000;

/// A `key = value` line of a dotenv or INI file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry<'text> {
    key: &'text str,
    value: &'text str,
}

impl<'text> Entry<'text> {
    /// A line of `key=value`; a line without `=` is a value with no key, so it is never sealed.
    pub(crate) fn parse(line: &'text str) -> Self {
        match line.split_once('=') {
            Some((key, value)) => Self {
                key: key.trim(),
                value: value.trim(),
            },
            None => Self {
                key: "",
                value: line.trim(),
            },
        }
    }

    pub(crate) const fn key(&self) -> &'text str {
        self.key
    }

    /// Whether the value is acceptable under `policy`.
    pub(crate) fn is_sealed(&self, policy: &Policy) -> bool {
        !policy.requires(&[self.key]) || is_sealed_text(self.value)
    }
}

/// Whether `text` is empty or an `ENC[...]` value.
pub(crate) fn is_sealed_text(text: &str) -> bool {
    text.is_empty() || (text.starts_with("ENC[") && text.ends_with(']'))
}

/// A suffix and a regex that select keys.
#[derive(Debug)]
struct Pattern {
    suffix: Option<String>,
    regex: Option<Regex>,
}

impl Pattern {
    /// The pattern named by `<base>_suffix` and `<base>_regex`; `None` when the regex is invalid.
    fn read(lookup: &impl Fn(&str) -> Option<String>, base: &str) -> Option<Self> {
        let suffix = lookup(&format!("{base}_suffix")).filter(|text| !text.is_empty());
        let source = lookup(&format!("{base}_regex")).filter(|text| !text.is_empty());
        let regex = match source {
            Some(text) => Some(compile(&text)?),
            None => None,
        };
        Some(Self { suffix, regex })
    }

    const fn is_set(&self) -> bool {
        self.suffix.is_some() || self.regex.is_some()
    }

    fn matches(&self, key: &str) -> bool {
        let by_suffix = self
            .suffix
            .as_ref()
            .is_some_and(|suffix| key.ends_with(suffix.as_str()));
        by_suffix || self.regex.as_ref().is_some_and(|regex| regex.is_match(key))
    }
}

fn compile(source: &str) -> Option<Regex> {
    RegexBuilder::new(source)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .ok()
}

/// The keys a file leaves in plaintext (`unencrypted_*`) or encrypts alone (`encrypted_*`).
#[derive(Debug)]
pub(crate) struct Policy {
    unencrypted: Pattern,
    encrypted: Pattern,
}

impl Policy {
    /// The policy a file's metadata describes, read through `lookup`; `None` when a regex in it is
    /// invalid, so the file is refused.
    pub(crate) fn read(lookup: impl Fn(&str) -> Option<String>) -> Option<Self> {
        Some(Self {
            unencrypted: Pattern::read(&lookup, "unencrypted")?,
            encrypted: Pattern::read(&lookup, "encrypted")?,
        })
    }

    /// The policy from the metadata `entries`, whose keys are `<prefix><name>`.
    pub(crate) fn from_entries(entries: &[Entry<'_>], prefix: &str) -> Option<Self> {
        Self::read(|name| {
            let wanted = format!("{prefix}{name}");
            let found = entries.iter().find(|entry| entry.key == wanted);
            found.map(|entry| entry.value.to_owned())
        })
    }

    /// Whether the value at the key `path` (outermost key first) must be `ENC[...]`: a key that
    /// matches `unencrypted_*` frees its whole subtree, and `encrypted_*` limits the check to
    /// the subtrees under a key that matches.
    pub(crate) fn requires(&self, path: &[&str]) -> bool {
        if path.iter().any(|key| self.unencrypted.matches(key)) {
            return false;
        }
        !self.encrypted.is_set() || path.iter().any(|key| self.encrypted.matches(key))
    }
}
