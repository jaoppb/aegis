//! Writes sections as the INI library of `sops` does, with its alignment and quoting.

use super::model::{Entry, Section};
use crate::engine::buffer::Sink;

/// How a key is surrounded so that it reads back as itself.
fn key_quote(key: &str) -> &'static str {
    if key.contains(['"', '=', ':']) {
        "`"
    } else if key.contains('`') {
        "\"\"\""
    } else {
        ""
    }
}

/// How a value is surrounded so that it reads back as itself.
fn value_quote(value: &str) -> &'static str {
    if value.contains(['\n', '`']) {
        "\"\"\""
    } else if value.contains(['#', ';']) {
        "`"
    } else if value.trim().len() == value.len() {
        ""
    } else {
        "\""
    }
}

/// The columns a key takes, as the library counts them.
fn width(key: &str) -> usize {
    let extra = match key_quote(key) {
        "`" => 2,
        "" => 0,
        _ => 6,
    };
    key.len().saturating_add(extra)
}

/// One line of a comment, keeping its own marker and adding `; ` to a line without one.
fn put_comment_line(sink: &mut dyn Sink, line: &str, unmarked: &str) {
    let marker = ['#', ';'].into_iter().find(|mark| line.starts_with(*mark));
    let split = marker.and_then(|_| line.split_at_checked(1));
    let [mark, space, text] = split.map_or(["; ", "", unmarked], |(mark, rest)| {
        [mark, " ", rest.trim()]
    });
    sink.put(mark);
    sink.put(space);
    sink.put(text);
    sink.put("\n");
}

fn put_value(sink: &mut dyn Sink, value: &str) {
    let quote = value_quote(value);
    sink.put(" = ");
    sink.put(quote);
    sink.put(value);
    sink.put(quote);
    sink.put("\n");
}

fn put_entry(sink: &mut dyn Sink, entry: &Entry, align: usize) {
    for line in entry
        .comment()
        .split('\n')
        .filter(|_| !entry.comment().is_empty())
    {
        put_comment_line(sink, line, line.trim());
    }
    let quote = key_quote(entry.key());
    sink.put(quote);
    sink.put(entry.key());
    sink.put(quote);
    let written = entry
        .key()
        .len()
        .saturating_add(quote.len().saturating_mul(2));
    for _ in written..align {
        sink.put(" ");
    }
    put_value(sink, entry.value());
}

/// Where a section sits in the file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    First,
    Later,
}

fn put_section_comment(sink: &mut dyn Sink, comment: &str) {
    let lines = comment.split('\n').filter(|_| !comment.is_empty());
    for line in lines {
        put_comment_line(sink, line, line);
    }
}

fn put_keys(sink: &mut dyn Sink, entries: &[Entry]) {
    let align = entries.iter().map(|entry| width(entry.key())).max();
    let align = align.unwrap_or_default();
    for entry in entries {
        put_entry(sink, entry, align);
    }
}

/// The header and keys of `section`; `false` for an unnamed section with nothing to write.
fn put_section(sink: &mut dyn Sink, section: &Section, position: Position) -> bool {
    put_section_comment(sink, section.comment());
    let unnamed = position == Position::First && section.name().eq_ignore_ascii_case("DEFAULT");
    if unnamed && section.entries().is_empty() {
        return false;
    }
    if !unnamed {
        sink.put("[");
        sink.put(section.name());
        sink.put("]\n");
    }
    put_keys(sink, section.entries());
    true
}

/// Write `sections`, one blank line between them.
pub(super) fn write(sink: &mut dyn Sink, sections: &[Section]) {
    for (index, section) in sections.iter().enumerate() {
        let position = [Position::Later, Position::First];
        let first = usize::from(index == 0);
        let position = position.get(first).copied().unwrap_or(Position::Later);
        let written = put_section(sink, section, position);
        let followed = index.saturating_add(1) < sections.len();
        (written && followed).then(|| sink.put("\n"));
    }
}
