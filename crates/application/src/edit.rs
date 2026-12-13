//! Rewrites the `image:` of one service in the text of a `compose.yaml`, leaving every other byte
//! of the file as it was.

use std::cmp::Ordering;
use std::ops::Range;

use aegis_domain::{ComposeSource, ImageRef, ServiceName};

/// Why an image could not be rewritten in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    /// The file has no block `services:` in the usual form.
    #[error("the compose file has no `services:` block")]
    NoServices,
    /// The service is not declared exactly once in the usual form.
    #[error("the service is not declared once as a plain key")]
    ServiceNotFound,
    /// The service has no single `image:` line of its own.
    #[error("the service has no single `image:` line")]
    ImageNotFound,
    /// The `image:` value is an anchor, an alias, a tag, a block or an escaped string.
    #[error("the `image:` value is not a plain or quoted string")]
    Unsupported,
    /// The file names another image than the one that was checked.
    #[error("the `image:` value is not the one that was checked")]
    Changed,
}

/// The image of a service, and the one it becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageEdit {
    service: ServiceName,
    from: ImageRef,
    onto: ImageRef,
}

impl ImageEdit {
    /// The service `service` moves from the image `from` onto the image `onto`.
    #[must_use]
    pub const fn new(service: ServiceName, from: ImageRef, onto: ImageRef) -> Self {
        Self {
            service,
            from,
            onto,
        }
    }

    /// A line that says what the edit does, for a description.
    #[must_use]
    pub fn summary(&self) -> String {
        let service = &self.service;
        format!("- `{service}`: `{}` to `{}`", self.from, self.onto)
    }

    /// `source` with the image of the service rewritten.
    ///
    /// # Errors
    ///
    /// Returns an [`EditError`] when the file does not hold the service and its image in a shape
    /// that a one-line edit can change safely, or holds another image than the one that was
    /// checked.
    pub fn apply(&self, source: &ComposeSource) -> Result<ComposeSource, EditError> {
        let document = Document::from_text(source.as_str());
        let index = document.image_line(self.service.as_str())?;
        let line = document.line(index).ok_or(EditError::ImageNotFound)?;
        let value = line.value()?;
        let found = line.get(value.clone());
        let checked = found == self.from.as_str();
        checked.then_some(()).ok_or(EditError::Changed)?;
        let rewritten = line.with(value, self.onto.as_str());
        Ok(ComposeSource::new(document.replacing(index, &rewritten)))
    }
}

/// How many spaces a line is indented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Indent(usize);

/// A run of lines and how deep the lines of its first level are indented.
struct Scope {
    range: Range<usize>,
    indent: Indent,
}

/// One line of the file, with its line ending.
#[derive(Debug, Clone, Copy)]
struct Line<'text>(&'text str);

impl<'text> Line<'text> {
    fn indent(self) -> Indent {
        let bare = self.0.trim_start_matches(' ');
        Indent(self.0.len().saturating_sub(bare.len()))
    }

    fn content(self) -> &'text str {
        self.0.trim_start_matches(' ')
    }

    fn is_significant(self) -> bool {
        let content = self.content().trim_end();
        !content.is_empty() && !content.starts_with('#')
    }

    /// What follows `key:` on the line, when the line starts with that key.
    fn after_key(self, key: &str) -> Option<&'text str> {
        self.content().strip_prefix(key)?.strip_prefix(':')
    }

    /// Where the text after `key:` starts in the line.
    fn rest_start(self, key: &str) -> usize {
        self.indent().0.saturating_add(key.len()).saturating_add(1)
    }

    fn get(self, range: Range<usize>) -> &'text str {
        self.0.get(range).unwrap_or_default()
    }

    /// The line with `range` replaced by `text`.
    fn with(self, range: Range<usize>, text: &str) -> String {
        let before = self.0.get(..range.start).unwrap_or_default();
        let after = self.0.get(range.end..).unwrap_or_default();
        format!("{before}{text}{after}")
    }

    /// Where the value of an `image:` line is, without its quotes.
    fn value(self) -> Result<Range<usize>, EditError> {
        let start = self.rest_start("image");
        let rest = self.0.get(start..).ok_or(EditError::Unsupported)?;
        let lead = rest.len().saturating_sub(rest.trim_start().len());
        let text = rest.trim_start();
        let within = match text.chars().next() {
            Some(quote @ ('"' | '\'')) => quoted(text, quote)?,
            Some(first) if !"&*!|>{[%@`#".contains(first) => plain(text)?,
            _ => return Err(EditError::Unsupported),
        };
        let begin = start.saturating_add(lead);
        Ok(begin.saturating_add(within.start)..begin.saturating_add(within.end))
    }
}

/// The value of a quoted scalar inside `text`, which starts with `quote`. A backslash escape or
/// text other than a comment after the closing quote is not handled.
fn quoted(text: &str, quote: char) -> Result<Range<usize>, EditError> {
    let inner = text.get(1..).unwrap_or_default();
    let length = inner.find(quote).ok_or(EditError::Unsupported)?;
    let tail = inner.get(length.saturating_add(1)..).unwrap_or_default();
    let value = inner.get(..length).unwrap_or_default();
    let escaped = quote == '"' && value.contains('\\');
    let spaced = tail.is_empty() || tail.starts_with(char::is_whitespace);
    let ends = tail.trim().is_empty() || tail.trim_start().starts_with('#');
    if escaped || !spaced || !ends {
        return Err(EditError::Unsupported);
    }
    Ok(1..length.saturating_add(1))
}

/// The value of a plain scalar at the start of `text`, up to a comment or the end of the line.
fn plain(text: &str) -> Result<Range<usize>, EditError> {
    let end = text.find(" #").unwrap_or(text.len());
    let value = text.get(..end).unwrap_or_default().trim_end();
    if value.is_empty() || value.contains(": ") {
        return Err(EditError::Unsupported);
    }
    Ok(0..value.len())
}

/// The one line of `found`, or `error` when there is none or there are several.
fn only(found: &[usize], error: EditError) -> Result<usize, EditError> {
    let single = found.len() == 1;
    found.first().copied().filter(|_| single).ok_or(error)
}

/// The lines of a file.
#[derive(Debug)]
struct Document<'text>(Vec<Line<'text>>);

impl<'text> Document<'text> {
    fn from_text(text: &'text str) -> Self {
        Self(text.split_inclusive('\n').map(Line).collect())
    }

    fn line(&self, index: usize) -> Option<Line<'text>> {
        self.0.get(index).copied()
    }

    /// The text with the line at `index` replaced by `line`.
    fn replacing(&self, index: usize, line: &str) -> String {
        let lines = self.0.iter().enumerate();
        lines
            .map(|(position, each)| match position.cmp(&index) {
                Ordering::Equal => line,
                _ => each.0,
            })
            .collect()
    }

    /// The lines after the one at `header` that are indented deeper than `indent`, and how deep
    /// their first level is.
    fn inside(&self, header: usize, indent: Indent) -> Option<Scope> {
        let start = header.saturating_add(1);
        let rest = self.0.iter().enumerate().skip(start);
        let mut significant = rest.filter(|(_, line)| line.is_significant());
        let end = significant
            .find(|(_, line)| line.indent() <= indent)
            .map_or(self.0.len(), |(position, _)| position);
        let span = end.saturating_sub(start);
        let mut inner = self.0.iter().skip(start).take(span);
        let first = inner.find(|line| line.is_significant())?;
        Some(Scope {
            range: start..end,
            indent: first.indent(),
        })
    }

    /// The lines of `scope` that start with `key:` on its first level.
    fn keyed(&self, scope: &Scope, key: &str) -> Vec<usize> {
        let span = scope.range.end.saturating_sub(scope.range.start);
        let lines = self.0.iter().enumerate().skip(scope.range.start).take(span);
        let found = lines.filter(|(_, line)| line.indent() == scope.indent);
        let keyed = found.filter(|(_, line)| line.after_key(key).is_some());
        keyed.map(|(position, _)| position).collect()
    }

    fn services(&self) -> Result<Scope, EditError> {
        let whole = Scope {
            range: 0..self.0.len(),
            indent: Indent(0),
        };
        let header = only(&self.keyed(&whole, "services"), EditError::NoServices)?;
        self.inside(header, Indent(0)).ok_or(EditError::NoServices)
    }

    /// The line of the one `image:` the service declares.
    fn image_line(&self, service: &str) -> Result<usize, EditError> {
        let services = self.services()?;
        let declared = self.keyed(&services, service);
        let header = only(&declared, EditError::ServiceNotFound)?;
        let body = self.inside(header, services.indent);
        let body = body.ok_or(EditError::ImageNotFound)?;
        only(&self.keyed(&body, "image"), EditError::ImageNotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(service: &str, from: &str, onto: &str) -> ImageEdit {
        ImageEdit::new(
            ServiceName::new(service).unwrap(),
            ImageRef::new(from).unwrap(),
            ImageRef::new(onto).unwrap(),
        )
    }

    fn apply(text: &str, edit: &ImageEdit) -> Result<String, EditError> {
        let source = ComposeSource::new(text);
        edit.apply(&source).map(|done| done.as_str().to_owned())
    }

    const FILE: &str = "# the stack\nname: demo\nservices:\n  # the database\n  db:\n    image: postgres:16 # pinned\n    restart: always\n  cache:\n    image: \"redis:7\"\n    command: [a]\n  web:\n    image: 'nginx:1'\n\nvolumes:\n  data: {}\n";

    #[test]
    fn only_the_image_of_the_named_service_changes_and_the_comment_stays() {
        let moved = apply(FILE, &edit("db", "postgres:16", "postgres:17")).unwrap();
        let expected = FILE.replace("image: postgres:16 # pinned", "image: postgres:17 # pinned");
        assert_eq!(moved, expected);
    }

    #[test]
    fn double_and_single_quotes_are_kept() {
        let cache = apply(FILE, &edit("cache", "redis:7", "redis:8")).unwrap();
        assert!(cache.contains("image: \"redis:8\"\n"));
        let web = apply(FILE, &edit("web", "nginx:1", "nginx:2")).unwrap();
        assert!(web.contains("image: 'nginx:2'\n"));
        assert!(web.contains("postgres:16"));
    }

    #[test]
    fn windows_line_endings_survive() {
        let text = FILE.replace('\n', "\r\n");
        let moved = apply(&text, &edit("db", "postgres:16", "postgres:17")).unwrap();
        assert_eq!(moved, text.replace("postgres:16", "postgres:17"));
    }

    #[test]
    fn a_file_without_a_trailing_newline_is_edited() {
        let text = "services:\n  db:\n    image: postgres:16";
        let moved = apply(text, &edit("db", "postgres:16", "postgres:17")).unwrap();
        assert_eq!(moved, "services:\n  db:\n    image: postgres:17");
    }

    #[test]
    fn an_image_that_is_not_the_checked_one_is_refused() {
        let error = apply(FILE, &edit("db", "postgres:15", "postgres:17")).unwrap_err();
        assert_eq!(error, EditError::Changed);
    }

    #[test]
    fn a_missing_service_or_image_is_refused() {
        let missing = apply(FILE, &edit("api", "a:1", "a:2")).unwrap_err();
        assert_eq!(missing, EditError::ServiceNotFound);
        let built = "services:\n  api:\n    build: .\n";
        let none = apply(built, &edit("api", "a:1", "a:2")).unwrap_err();
        assert_eq!(none, EditError::ImageNotFound);
    }

    #[test]
    fn a_duplicate_service_or_image_is_ambiguous() {
        let twice = "services:\n  db:\n    image: a:1\n  db:\n    image: a:1\n";
        let error = apply(twice, &edit("db", "a:1", "a:2")).unwrap_err();
        assert_eq!(error, EditError::ServiceNotFound);
        let images = "services:\n  db:\n    image: a:1\n    image: a:1\n";
        let error = apply(images, &edit("db", "a:1", "a:2")).unwrap_err();
        assert_eq!(error, EditError::ImageNotFound);
    }

    fn refused(value: &str) -> EditError {
        let text = format!("services:\n  db:\n    image: {value}\n");
        apply(&text, &edit("db", "a:1", "a:2")).unwrap_err()
    }

    #[test]
    fn an_anchor_an_alias_or_an_escape_is_refused() {
        let values = ["&base a:1", "*base", "!!str a:1", "|", "\"a\\x:1\""];
        assert!(
            values
                .iter()
                .all(|value| refused(value) == EditError::Unsupported)
        );
    }

    #[test]
    fn a_service_in_flow_style_or_a_file_without_services_is_refused() {
        let flow = apply("services: {db: {image: a:1}}\n", &edit("db", "a:1", "a:2"));
        assert_eq!(flow.unwrap_err(), EditError::NoServices);
        let none = apply("name: x\n", &edit("db", "a:1", "a:2"));
        assert_eq!(none.unwrap_err(), EditError::NoServices);
    }

    #[test]
    fn an_image_key_of_a_nested_block_is_not_the_services_own() {
        let text = "services:\n  db:\n    build:\n      image: a:1\n    labels:\n      x: y\n";
        let error = apply(text, &edit("db", "a:1", "a:2")).unwrap_err();
        assert_eq!(error, EditError::ImageNotFound);
    }
}
