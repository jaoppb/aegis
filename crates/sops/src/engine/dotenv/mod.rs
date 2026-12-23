//! The dotenv store: line by line, so the plaintext keeps the shape of the file.

use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::engine::buffer::{Plaintext, Sink};
use crate::engine::error::Error;
use crate::engine::flat;
use crate::engine::flatten::unflatten;
use crate::engine::metadata::Metadata;
use crate::engine::unsealer::Unsealer;

/// The prefix of the metadata entries.
pub(super) const PREFIX: &str = "sops_";

/// A line of a dotenv file, with its escaped newlines read.
pub(super) enum Line {
    Comment(Zeroizing<String>),
    Entry {
        key: String,
        value: Zeroizing<String>,
    },
}

impl std::fmt::Debug for Line {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Line(..)")
    }
}

impl Zeroize for Line {
    fn zeroize(&mut self) {
        match self {
            Self::Comment(comment) => comment.zeroize(),
            Self::Entry { value, .. } => value.zeroize(),
        }
    }
}

impl ZeroizeOnDrop for Line {}

fn line(text: &str) -> Result<Line, Error> {
    if let Some(comment) = text.strip_prefix('#') {
        return Ok(Line::Comment(Zeroizing::new(comment.to_owned())));
    }
    let (key, value) = text.split_once('=').ok_or(Error::Malformed)?;
    Ok(Line::Entry {
        key: key.to_owned(),
        value: Zeroizing::new(value.replace("\\n", "\n")),
    })
}

/// The non-empty lines of `text`, as `sops` reads them.
pub(super) fn parse(text: &str) -> Result<Vec<Line>, Error> {
    let lines = text.split('\n').filter(|text| !text.is_empty());
    lines.map(line).collect()
}

/// The metadata entry of `line`, without its prefix.
fn metadata_entry(line: &Line) -> Option<[&str; 2]> {
    match line {
        Line::Entry { key, value } => Some([key.strip_prefix(PREFIX)?, value.as_str()]),
        Line::Comment(_) => None,
    }
}

fn metadata(lines: &[Line]) -> Result<Metadata, Error> {
    let mut entries = lines.iter().filter_map(metadata_entry).peekable();
    entries.peek().ok_or(Error::Malformed)?;
    Metadata::read(&unflatten(entries)?)
}

/// Open one data line.
fn open(unsealer: &mut Unsealer, line: &Line) -> Result<Line, Error> {
    match line {
        Line::Comment(raw) => Ok(Line::Comment(unsealer.comment(&[], raw))),
        Line::Entry { key, value } => {
            let clear = unsealer.value(std::slice::from_ref(key), value)?;
            Ok(Line::Entry {
                key: key.clone(),
                value: flat::text_of(&clear),
            })
        }
    }
}

/// Write `value`, its newlines escaped, without copying it.
fn put_escaped(sink: &mut dyn Sink, value: &str) {
    let mut pieces = value.split('\n');
    sink.put(pieces.next().unwrap_or_default());
    pieces.for_each(|piece| {
        sink.put("\\n");
        sink.put(piece);
    });
}

/// Write one line of a plaintext file.
pub(super) fn write(sink: &mut dyn Sink, line: &Line) {
    match line {
        Line::Comment(comment) => {
            sink.put("#");
            sink.put(comment);
        }
        Line::Entry { key, value } => {
            sink.put(key);
            sink.put("=");
            put_escaped(sink, value);
        }
    }
    sink.put("\n");
}

/// Write `line` and hand the sink on to the next one.
fn written<'sink>(sink: &'sink mut dyn Sink, line: &Line) -> &'sink mut dyn Sink {
    write(sink, line);
    sink
}

/// Decrypt the dotenv `text`.
pub(super) fn decrypt(text: &str, identities: &[&dyn age::Identity]) -> Result<Plaintext, Error> {
    let lines = parse(text)?;
    let mut unsealer = Unsealer::open(metadata(&lines)?, identities)?;
    let data = lines.iter().filter(|line| metadata_entry(line).is_none());
    let opened = data.map(|line| open(&mut unsealer, line));
    let opened: Vec<Line> = opened.collect::<Result<_, _>>()?;
    unsealer.verify()?;
    Ok(Plaintext::render(|sink| {
        opened.iter().fold(sink, written);
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line) -> &str {
        match line {
            Line::Comment(comment) => comment,
            Line::Entry { value, .. } => value,
        }
    }

    #[test]
    fn a_line_hides_its_content_and_wipes_it() {
        let mut lines = parse("A=hunter2\n#hunter2\n").unwrap();
        assert_eq!(format!("{lines:?}"), "[Line(..), Line(..)]");
        lines.iter_mut().for_each(Zeroize::zeroize);
        assert!(lines.iter().map(text).all(str::is_empty));
    }
}
