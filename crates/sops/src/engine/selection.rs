//! Which values of a file are encrypted, as its metadata says.

use regex::{Regex, RegexBuilder};

use crate::engine::error::Error;

/// The largest compiled regex accepted from a file's metadata, whose author is not trusted.
const REGEX_SIZE_LIMIT: usize = 1_000_000;

/// A suffix and a regex that select keys.
#[derive(Debug, Default)]
pub(super) struct Pattern {
    suffix: Option<String>,
    regex: Option<Regex>,
}

fn compiled(source: &str) -> Result<Regex, Error> {
    let built = RegexBuilder::new(source)
        .size_limit(REGEX_SIZE_LIMIT)
        .build();
    built.map_err(|_| Error::Malformed)
}

impl Pattern {
    /// The pattern of a metadata `suffix` and `regex`; empty texts mean unset.
    pub(super) fn new(suffix: Option<String>, regex: Option<String>) -> Result<Self, Error> {
        let regex = regex.filter(|text| !text.is_empty());
        let regex = regex.map(|text| compiled(&text)).transpose()?;
        let suffix = suffix.filter(|text| !text.is_empty());
        Ok(Self { suffix, regex })
    }

    fn by_suffix(&self, path: &[String]) -> Option<bool> {
        let suffix = self.suffix.as_ref()?;
        Some(path.iter().any(|key| key.ends_with(suffix.as_str())))
    }

    fn by_regex(&self, path: &[String]) -> Option<bool> {
        let regex = self.regex.as_ref()?;
        Some(path.iter().any(|key| regex.is_match(key)))
    }
}

/// The keys a file leaves in plaintext (`unencrypted_*`) or encrypts alone (`encrypted_*`).
#[derive(Debug, Default)]
pub(super) struct Selection {
    unencrypted: Pattern,
    encrypted: Pattern,
}

impl Selection {
    pub(super) const fn new(unencrypted: Pattern, encrypted: Pattern) -> Self {
        Self {
            unencrypted,
            encrypted,
        }
    }

    /// Whether the value at the key `path` (outermost key first) is encrypted, applying the rules
    /// in the order `sops` does.
    pub(super) fn encrypts(&self, path: &[String]) -> bool {
        let freed = self.unencrypted.by_suffix(path) == Some(true);
        let chosen = self.encrypted.by_suffix(path).unwrap_or(!freed);
        let freed = self.unencrypted.by_regex(path) == Some(true);
        let chosen = chosen && !freed;
        self.encrypted.by_regex(path).unwrap_or(chosen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    #[test]
    fn a_suffix_frees_its_whole_subtree() {
        let free = Pattern::new(Some("_plain".to_owned()), None).unwrap();
        let selection = Selection::new(free, Pattern::default());
        assert!(selection.encrypts(&path(&["a", "b"])));
        assert!(!selection.encrypts(&path(&["a_plain", "b"])));
    }

    #[test]
    fn an_encrypted_regex_limits_encryption_to_matching_keys() {
        let only = Pattern::new(None, Some("^secret".to_owned())).unwrap();
        let selection = Selection::new(Pattern::default(), only);
        assert!(selection.encrypts(&path(&["secrets", "a"])));
        assert!(!selection.encrypts(&path(&["a"])));
    }

    #[test]
    fn an_invalid_regex_is_refused() {
        let broken = Pattern::new(None, Some("(".to_owned()));
        assert_eq!(broken.unwrap_err(), Error::Malformed);
    }
}
