//! Rewrites one pin of the `[images]` table in the text of an `aegis.toml`, leaving every other
//! byte of the file as it was.

use std::ops::Range;

use aegis_domain::{ComposeSource, ImageRef, Sidecar};

/// Why a pin could not be rewritten in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PinEditError {
    /// The file has no table `[images]` in the usual form.
    #[error("the file has no `[images]` table")]
    NoImages,
    /// The table does not hold the key exactly once in the usual form.
    #[error("the `[images]` table does not pin the image once as a plain key")]
    PinNotFound,
    /// The value is not a plain string between quotes.
    #[error("the pinned image is not a plain quoted string")]
    Unsupported,
    /// The file pins another image than the one that was checked.
    #[error("the pinned image is not the one that was checked")]
    Changed,
}

/// The image a sidecar is pinned to, and the one it becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinEdit {
    sidecar: Sidecar,
    from: ImageRef,
    onto: ImageRef,
}

impl PinEdit {
    /// The pin of `sidecar` moves from the image `from` onto the image `onto`.
    #[must_use]
    pub const fn new(sidecar: Sidecar, from: ImageRef, onto: ImageRef) -> Self {
        Self {
            sidecar,
            from,
            onto,
        }
    }

    /// The image the pin moves onto.
    #[must_use]
    pub const fn onto(&self) -> &ImageRef {
        &self.onto
    }

    /// A line that says what the edit does, for a description.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "- `{}`: `{}` to `{}`",
            self.sidecar.key(),
            self.from,
            self.onto
        )
    }

    /// `source` with the pin rewritten.
    ///
    /// # Errors
    ///
    /// Returns a [`PinEditError`] when the file does not pin the image in a shape that a one-line
    /// edit can change safely, or pins another image than the one that was checked.
    pub fn apply(&self, source: &ComposeSource) -> Result<ComposeSource, PinEditError> {
        let lines: Vec<&str> = source.as_str().split_inclusive('\n').collect();
        let index = self.pin_line(&lines)?;
        let line = lines.get(index).copied().unwrap_or_default();
        let value = value_range(line, self.sidecar.key())?;
        let found = line.get(value.clone()).unwrap_or_default();
        let checked = found == self.from.as_str();
        checked.then_some(()).ok_or(PinEditError::Changed)?;
        let before = line.get(..value.start).unwrap_or_default();
        let after = line.get(value.end..).unwrap_or_default();
        let rewritten = format!("{before}{}{after}", self.onto);
        Ok(ComposeSource::new(replacing(&lines, index, &rewritten)))
    }

    fn pin_line(&self, lines: &[&str]) -> Result<usize, PinEditError> {
        let table = images_table(lines)?;
        let key = self.sidecar.key();
        let mut found = table.filter(|index| names_key(lines.get(*index), key));
        let first = found.next().ok_or(PinEditError::PinNotFound)?;
        found
            .next()
            .map_or(Ok(first), |_| Err(PinEditError::PinNotFound))
    }
}

fn replacing(lines: &[&str], index: usize, line: &str) -> String {
    let each = lines.iter().enumerate();
    each.map(|(position, text)| if position == index { line } else { text })
        .collect()
}

/// The text of a header line without its comment and spaces, such as `[images]`.
fn header_of(line: &str) -> Option<&str> {
    let text = line.split('#').next().unwrap_or_default().trim();
    (text.starts_with('[') && text.ends_with(']')).then_some(text)
}

/// The indexes of the lines of the one `[images]` table.
fn images_table(lines: &[&str]) -> Result<Range<usize>, PinEditError> {
    let mut headers = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| header_of(line).map(|header| (index, header)));
    let start = headers
        .by_ref()
        .find(|(_, header)| *header == "[images]")
        .ok_or(PinEditError::NoImages)?
        .0;
    let end = headers.next().map_or(lines.len(), |(index, _)| index);
    Ok(start.saturating_add(1)..end)
}

fn names_key(line: Option<&&str>, key: &str) -> bool {
    let text = line.map_or("", |each| each.trim_start());
    let Some(rest) = text.strip_prefix(key) else {
        return false;
    };
    rest.trim_start().starts_with('=')
}

/// Where the value of the `key = "value"` line is, without its quotes.
fn value_range(line: &str, key: &str) -> Result<Range<usize>, PinEditError> {
    let indent = line.len().saturating_sub(line.trim_start().len());
    let after_key = indent.saturating_add(key.len());
    let rest = line.get(after_key..).ok_or(PinEditError::Unsupported)?;
    let equals = rest.find('=').ok_or(PinEditError::Unsupported)?;
    let start = after_key.saturating_add(equals).saturating_add(1);
    let tail = line.get(start..).ok_or(PinEditError::Unsupported)?;
    let lead = tail.len().saturating_sub(tail.trim_start().len());
    let within = quoted(tail.trim_start())?;
    let begin = start.saturating_add(lead);
    Ok(begin.saturating_add(within.start)..begin.saturating_add(within.end))
}

/// The value of a plain quoted string at the start of `text`, relative to `text`. A backslash
/// escape or anything but a comment after the closing quote is not handled.
fn quoted(text: &str) -> Result<Range<usize>, PinEditError> {
    let quote = text
        .chars()
        .next()
        .filter(|first| matches!(first, '"' | '\''))
        .ok_or(PinEditError::Unsupported)?;
    let inner = text.get(1..).unwrap_or_default();
    let length = inner.find(quote).ok_or(PinEditError::Unsupported)?;
    let trailing = inner.get(length.saturating_add(1)..).unwrap_or_default();
    let ends = trailing.trim().is_empty() || trailing.trim_start().starts_with('#');
    let escaped = inner.get(..length).unwrap_or_default().contains('\\');
    (ends && !escaped)
        .then_some(1..length.saturating_add(1))
        .ok_or(PinEditError::Unsupported)
}
