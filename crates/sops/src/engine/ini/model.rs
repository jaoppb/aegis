//! A section and its keys.

use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// A `key = value` line with the comment above it.
pub(super) struct Entry {
    key: String,
    value: Zeroizing<String>,
    comment: Zeroizing<String>,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Entry(..)")
    }
}

impl Zeroize for Entry {
    fn zeroize(&mut self) {
        self.value.zeroize();
        self.comment.zeroize();
    }
}

impl ZeroizeOnDrop for Entry {}

impl Entry {
    pub(super) fn new(key: &str, value: &str, comment: &str) -> Self {
        Self {
            key: key.to_owned(),
            value: Zeroizing::new(value.to_owned()),
            comment: Zeroizing::new(comment.to_owned()),
        }
    }

    pub(super) fn key(&self) -> &str {
        &self.key
    }

    pub(super) fn value(&self) -> &str {
        &self.value
    }

    /// The comment without its marker.
    pub(super) fn comment(&self) -> &str {
        &self.comment
    }

    /// The same key with its decrypted value and comment.
    pub(super) fn opened(&self, value: Zeroizing<String>, comment: Zeroizing<String>) -> Self {
        Self {
            key: self.key.clone(),
            value,
            comment,
        }
    }

    /// The pair the metadata holds, its escaped newlines read.
    pub(super) fn metadata(&self) -> [String; 2] {
        [self.key.clone(), self.value.replace("\\n", "\n")]
    }
}

/// A `[name]` section.
pub(super) struct Section {
    name: String,
    comment: Zeroizing<String>,
    entries: Vec<Entry>,
}

impl std::fmt::Debug for Section {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Section(..)")
    }
}

impl Zeroize for Section {
    fn zeroize(&mut self) {
        self.comment.zeroize();
        self.entries.iter_mut().for_each(Zeroize::zeroize);
    }
}

impl ZeroizeOnDrop for Section {}

impl Section {
    pub(super) fn new(name: &str, comment: &str) -> Self {
        Self {
            name: name.to_owned(),
            comment: Zeroizing::new(comment.to_owned()),
            entries: Vec::new(),
        }
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn comment(&self) -> &str {
        &self.comment
    }

    pub(super) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Add `entry`; a key already in the section takes its value and comment in place.
    pub(super) fn put(&mut self, entry: Entry) {
        let found = self.entries.iter_mut().find(|old| old.key == entry.key);
        match found {
            Some(old) => *old = entry,
            None => self.entries.push(entry),
        }
    }

    /// The same section with its decrypted comment and entries.
    pub(super) fn opened(&self, comment: Zeroizing<String>, entries: Vec<Entry>) -> Self {
        Self {
            name: self.name.clone(),
            comment,
            entries,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_and_its_entries_hide_their_content_and_wipe_it() {
        let mut section = Section::new("s", "hunter2");
        section.put(Entry::new("key", "hunter2", "hunter2"));
        assert_eq!(format!("{section:?}"), "Section(..)");
        assert_eq!(format!("{:?}", section.entries()), "[Entry(..)]");
        section.zeroize();
        let wiped = section.entries().iter();
        let mut wiped = wiped.map(|entry| [entry.value(), entry.comment()]);
        assert!(wiped.all(|texts| texts == ["", ""]));
        assert_eq!(section.comment(), "");
    }
}
