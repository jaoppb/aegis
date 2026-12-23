//! Rebuilds the metadata tree from the flattened keys of dotenv and INI files, such as
//! `key_groups__list_0__map_age__list_0__map_enc`.

use serde_norway::{Mapping, Value};

use crate::engine::error::Error;

/// No real file has more entries in a list; a larger index is refused.
const LIST_LIMIT: usize = 256;

/// One step of a flattened key.
enum Step<'key> {
    Name(&'key str),
    Index(usize),
}

/// The text of `rest` up to the next separator, and what follows.
fn split_token(rest: &str) -> [&str; 2] {
    let found = [rest.find("__map_"), rest.find("__list_")];
    let end = found.into_iter().flatten().min().unwrap_or(rest.len());
    rest.split_at_checked(end).map_or([rest, ""], Into::into)
}

/// A step and what follows it.
struct Parsed<'key> {
    step: Step<'key>,
    rest: &'key str,
}

/// The next step of `rest`, which starts with a separator, and what follows.
fn next_step(rest: &str) -> Result<Parsed<'_>, Error> {
    if let Some(after) = rest.strip_prefix("__map_") {
        let [name, rest] = split_token(after);
        let step = Step::Name(name);
        return Ok(Parsed { step, rest });
    }
    let after = rest.strip_prefix("__list_").ok_or(Error::Malformed)?;
    let [number, rest] = split_token(after);
    let index = number.parse::<usize>().ok();
    let index = index.filter(|index| *index < LIST_LIMIT);
    let step = Step::Index(index.ok_or(Error::Malformed)?);
    Ok(Parsed { step, rest })
}

fn steps(key: &str) -> Result<Vec<Step<'_>>, Error> {
    let [first, mut rest] = split_token(key);
    let mut found = vec![Step::Name(first)];
    while !rest.is_empty() {
        let parsed = next_step(rest)?;
        found.push(parsed.step);
        rest = parsed.rest;
    }
    Ok(found)
}

/// The child of `node` at `step`, creating the container and the empty child as needed.
fn child<'node>(node: &'node mut Value, step: &Step<'_>) -> Result<&'node mut Value, Error> {
    match step {
        Step::Name(name) => named(node, name),
        Step::Index(index) => indexed(node, *index),
    }
}

fn named<'node>(node: &'node mut Value, name: &str) -> Result<&'node mut Value, Error> {
    if node.is_null() {
        *node = Value::Mapping(Mapping::new());
    }
    let mapping = node.as_mapping_mut().ok_or(Error::Malformed)?;
    let key = Value::String(name.to_owned());
    Ok(mapping.entry(key).or_insert(Value::Null))
}

fn indexed(node: &mut Value, index: usize) -> Result<&mut Value, Error> {
    if node.is_null() {
        *node = Value::Sequence(Vec::new());
    }
    let list = node.as_sequence_mut().ok_or(Error::Malformed)?;
    let length = list.len().max(index.saturating_add(1));
    list.resize(length, Value::Null);
    list.get_mut(index).ok_or(Error::Malformed)
}

fn place(root: &mut Value, key: &str, text: &str) -> Result<(), Error> {
    let found = steps(key)?;
    let node = found.iter().try_fold(root, child)?;
    node.is_null().then_some(()).ok_or(Error::Malformed)?;
    *node = Value::String(text.to_owned());
    Ok(())
}

/// The tree the flattened `entries` describe.
pub(super) fn unflatten<'entry>(
    entries: impl Iterator<Item = [&'entry str; 2]>,
) -> Result<Value, Error> {
    let mut root = Value::Mapping(Mapping::new());
    for [key, text] in entries {
        place(&mut root, key, text)?;
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_lists_and_maps_are_rebuilt() {
        let entries = [
            ["key_groups__list_0__map_age__list_1__map_enc", "e"],
            ["shamir_threshold", "2"],
        ];
        let tree = unflatten(entries.into_iter()).unwrap();
        let text = serde_norway::to_string(&tree).unwrap();
        assert!(text.contains("shamir_threshold: '2'"), "{text}");
        assert!(text.contains("- enc: e"), "{text}");
    }

    #[test]
    fn a_repeated_key_and_a_huge_index_are_refused() {
        let twice = [["a", "1"], ["a", "2"]];
        assert!(unflatten(twice.into_iter()).is_err());
        let huge = [["a__list_100000", "1"]];
        assert!(unflatten(huge.into_iter()).is_err());
    }
}
