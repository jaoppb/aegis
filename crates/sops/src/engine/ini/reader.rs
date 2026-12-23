//! Reads an encrypted INI file as the INI library of `sops` does. Multi-line and quoted values are
//! refused: `sops` writes none into an encrypted file.

use super::model::{Entry, Section};
use crate::engine::error::Error;

/// The name of the section before the first header.
const DEFAULT_SECTION: &str = "DEFAULT";

/// The sections read so far and the comment lines waiting for the next header or key.
struct Reader {
    sections: Vec<Section>,
    comment: String,
}

/// The comment text without its marker.
fn strip_marker(comment: &str) -> &str {
    let trimmed = comment.trim();
    if trimmed.starts_with(';') {
        trimmed.trim_start_matches([';', ' '])
    } else if trimmed.starts_with('#') {
        trimmed.trim_start_matches(['#', ' '])
    } else {
        trimmed
    }
}

/// The key of `line` and the text after its delimiter.
fn split_key(line: &str) -> Result<[&str; 2], Error> {
    let quote = ['"', '`'].into_iter().find(|mark| line.starts_with(*mark));
    let closing = |mark| line.get(1..).and_then(|rest| rest.find(mark));
    let from = quote.map_or(Some(0), closing).ok_or(Error::Malformed)?;
    let found = line.get(from..).and_then(|rest| rest.find(['=', ':']));
    let delimiter = found.and_then(|found| found.checked_add(from));
    let (key, rest) = delimiter
        .and_then(|delimiter| line.split_at_checked(delimiter))
        .ok_or(Error::Malformed)?;
    let value = rest.get(1..).ok_or(Error::Malformed)?;
    let key = key.trim().trim_matches(['"', '`']).trim();
    let named = !key.is_empty() && key != "-";
    named.then_some([key, value]).ok_or(Error::Malformed)
}

/// `value` without a pair of quotes around it.
fn unquoted(value: &str) -> &str {
    let inner = ['"', '\''].into_iter().find_map(|mark| {
        let inner = value.strip_prefix(mark)?.strip_suffix(mark)?;
        (!inner.contains(mark)).then_some(inner)
    });
    inner.unwrap_or(value)
}

impl Reader {
    /// The comment waiting, without its marker, which is then forgotten.
    fn take_comment(&mut self) -> String {
        let comment = strip_marker(&self.comment).to_owned();
        self.comment.clear();
        comment
    }

    fn header(&mut self, line: &str) -> Result<(), Error> {
        let rest = line.strip_prefix('[').ok_or(Error::Malformed)?;
        let (name, after) = rest.rsplit_once(']').ok_or(Error::Malformed)?;
        (!name.is_empty()).then_some(()).ok_or(Error::Malformed)?;
        let marked = after.find(['#', ';']).and_then(|start| after.get(start..));
        self.comment.push_str(marked.unwrap_or_default());
        let comment = self.take_comment();
        self.sections.push(Section::new(name, &comment));
        Ok(())
    }

    /// The value of a key line, moving an inline comment to the waiting comment.
    fn value<'line>(&mut self, text: &'line str) -> Result<&'line str, Error> {
        let text = text.trim();
        let multiline = text.starts_with("\"\"\"") || text.starts_with('`');
        (!multiline && !text.ends_with('\\'))
            .then_some(())
            .ok_or(Error::Malformed)?;
        let start = text.find(['#', ';']).unwrap_or(text.len());
        let (value, comment) = text.split_at_checked(start).ok_or(Error::Malformed)?;
        self.comment.push_str(comment);
        Ok(unquoted(value.trim()))
    }

    fn entry(&mut self, line: &str) -> Result<(), Error> {
        let [key, rest] = split_key(line)?;
        let value = self.value(rest)?;
        let comment = self.take_comment();
        let section = self.sections.last_mut().ok_or(Error::Malformed)?;
        section.put(Entry::new(key, value, &comment));
        Ok(())
    }

    fn line(&mut self, line: &str) -> Result<(), Error> {
        let line = line.trim_start();
        match line.chars().next() {
            None => Ok(()),
            Some('#' | ';') => Ok(()).inspect(|()| self.comment.push_str(line)),
            Some('[') => self.header(line.trim_end()),
            Some(_) => self.entry(line.trim_end_matches(['\r', '\n'])),
        }
    }
}

/// The sections of `text`, the unnamed one first.
pub(super) fn read(text: &str) -> Result<Vec<Section>, Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = Reader {
        sections: vec![Section::new(DEFAULT_SECTION, "")],
        comment: String::new(),
    };
    text.split_inclusive('\n')
        .try_for_each(|line| reader.line(line))?;
    Ok(reader.sections)
}
