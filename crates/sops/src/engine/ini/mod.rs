//! The INI store: sections and keys, read and written as the INI library of `sops` does.

use crate::engine::buffer::Plaintext;
use crate::engine::error::Error;
use crate::engine::flat;
use crate::engine::flatten::unflatten;
use crate::engine::metadata::Metadata;
use crate::engine::unsealer::Unsealer;

mod model;
mod reader;
mod writer;

use model::{Entry, Section};

/// The section the metadata sits in.
const METADATA_SECTION: &str = "sops";

fn metadata(sections: &[Section]) -> Result<Metadata, Error> {
    let mut found = sections
        .iter()
        .filter(|section| section.name() == METADATA_SECTION);
    let section = found.next().ok_or(Error::Malformed)?;
    found
        .next()
        .is_none()
        .then_some(())
        .ok_or(Error::Malformed)?;
    let entries: Vec<[String; 2]> = section.entries().iter().map(Entry::metadata).collect();
    let pairs = entries
        .iter()
        .map(|[key, value]| [key.as_str(), value.as_str()]);
    Metadata::read(&unflatten(pairs)?)
}

fn open_entry(unsealer: &mut Unsealer, name: &str, entry: &Entry) -> Result<Entry, Error> {
    let path = [name.to_owned(), entry.key().to_owned()];
    let clear = unsealer.value(&path, entry.value())?;
    let comment = unsealer.comment(&path[..1], entry.comment());
    Ok(entry.opened(flat::text_of(&clear), comment))
}

/// Open a section: its comment, then each key and the comment that follows it.
fn open(unsealer: &mut Unsealer, section: &Section) -> Result<Section, Error> {
    let path = [section.name().to_owned()];
    let comment = unsealer.comment(&path, section.comment());
    let entries = section.entries().iter();
    let entries = entries.map(|entry| open_entry(unsealer, section.name(), entry));
    let entries = entries.collect::<Result<Vec<_>, _>>()?;
    Ok(section.opened(comment, entries))
}

/// Decrypt the INI `text`.
pub(super) fn decrypt(text: &str, identities: &[&dyn age::Identity]) -> Result<Plaintext, Error> {
    let sections = reader::read(text)?;
    let mut unsealer = Unsealer::open(metadata(&sections)?, identities)?;
    let data = sections
        .iter()
        .filter(|section| section.name() != METADATA_SECTION);
    let opened = data.map(|section| open(&mut unsealer, section));
    let opened: Vec<Section> = opened.collect::<Result<_, _>>()?;
    unsealer.verify()?;
    Ok(Plaintext::render(|sink| writer::write(sink, &opened)))
}
