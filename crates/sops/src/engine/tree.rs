//! The YAML and JSON stores: the values are opened in place and the document is written again, in
//! Aegis's own layout and without comments.

use serde_norway::{Mapping, Number, Value};
use zeroize::Zeroizing;

use crate::engine::buffer::Plaintext;
use crate::engine::error::Error;
use crate::engine::metadata::Metadata;
use crate::engine::sealed::{Clear, Kind};
use crate::engine::unsealer::Unsealer;

/// The key of the metadata.
const METADATA: &str = "sops";

/// The text Go hashes for a number.
fn number_text(number: &Number) -> String {
    let float = number.as_f64().filter(|_| number.is_f64());
    match float {
        Some(value) if value.is_nan() => "NaN".to_owned(),
        Some(value) if value == f64::INFINITY => "+Inf".to_owned(),
        Some(value) if value == f64::NEG_INFINITY => "-Inf".to_owned(),
        Some(value) => value.to_string(),
        None => number.to_string(),
    }
}

/// The typed value an opened entry becomes; a comment becomes nothing.
fn typed(clear: &Clear) -> Result<Option<Value>, Error> {
    let text = clear.text();
    let value = match clear.kind() {
        Kind::Comment => return Ok(None),
        Kind::Int => Value::Number(text.parse::<i64>().map_err(|_| Error::Malformed)?.into()),
        Kind::Float => Value::Number(text.parse::<f64>().map_err(|_| Error::Malformed)?.into()),
        Kind::Bool => Value::Bool(boolean(text)?),
        Kind::Str | Kind::Bytes | Kind::Time => Value::String(text.to_owned()),
    };
    Ok(Some(value))
}

fn boolean(text: &str) -> Result<bool, Error> {
    match text {
        "True" | "true" => Ok(true),
        "False" | "false" => Ok(false),
        _ => Err(Error::Malformed),
    }
}

/// Walks a document in order, keeping the path of keys.
struct Walker {
    unsealer: Unsealer,
    path: Vec<String>,
}

impl Walker {
    fn scalar(&mut self, hashed: &str, value: Value) -> Result<Option<Value>, Error> {
        self.unsealer.plain(&self.path, hashed)?;
        Ok(Some(value))
    }

    fn node(&mut self, value: Value) -> Result<Option<Value>, Error> {
        match value {
            Value::Mapping(mapping) => self.mapping(mapping, None).map(Some),
            Value::Sequence(items) => self.list(items).map(Some),
            Value::String(text) => typed(&self.unsealer.value(&self.path, &text)?),
            Value::Number(ref number) => self.scalar(&number_text(number), value),
            Value::Bool(true) => self.scalar("True", value),
            Value::Bool(false) => self.scalar("False", value),
            Value::Null => Ok(Some(Value::Null)),
            Value::Tagged(_) => Err(Error::Malformed),
        }
    }

    fn entry(&mut self, key: &Value, child: Value) -> Result<Option<Value>, Error> {
        let name = key.as_str().ok_or(Error::Malformed)?;
        self.path.push(name.to_owned());
        let opened = self.node(child);
        self.path.pop();
        opened
    }

    /// The opened entry as a mapping of one, or of none when the value was a comment.
    fn keyed(&mut self, key: &Value, child: Value) -> Result<Mapping, Error> {
        let value = self.entry(key, child)?;
        let kept = value.into_iter().map(|value| (key.clone(), value));
        Ok(kept.collect())
    }

    fn mapping(&mut self, mapping: Mapping, skipped: Option<&str>) -> Result<Value, Error> {
        let kept = mapping
            .into_iter()
            .filter(|(key, _)| skipped.is_none() || key.as_str() != skipped);
        let opened = kept.map(|(key, child)| self.keyed(&key, child));
        let opened = opened.collect::<Result<Vec<_>, _>>()?;
        Ok(Value::Mapping(opened.into_iter().flatten().collect()))
    }

    fn list(&mut self, items: Vec<Value>) -> Result<Value, Error> {
        let opened = items
            .into_iter()
            .filter_map(|item| self.node(item).transpose());
        opened.collect::<Result<_, _>>().map(Value::Sequence)
    }
}

/// The document of `text` with every value opened and the metadata removed.
pub(super) fn opened(text: &str, identities: &[&dyn age::Identity]) -> Result<Value, Error> {
    let document: Value = serde_norway::from_str(text).map_err(|_| Error::Malformed)?;
    let Value::Mapping(mapping) = document else {
        return Err(Error::Malformed);
    };
    let sops = mapping.get(METADATA).ok_or(Error::Malformed)?;
    let mut walker = Walker {
        unsealer: Unsealer::open(Metadata::read(sops)?, identities)?,
        path: Vec::new(),
    };
    let document = walker.mapping(mapping, Some(METADATA))?;
    walker.unsealer.verify()?;
    Ok(document)
}

pub(super) fn decrypt_yaml(
    text: &str,
    identities: &[&dyn age::Identity],
) -> Result<Plaintext, Error> {
    let written = serde_norway::to_string(&opened(text, identities)?);
    let written = written.map_err(|_| Error::Malformed)?;
    Ok(Plaintext::new(Zeroizing::new(written)))
}

pub(super) fn decrypt_json(
    text: &str,
    identities: &[&dyn age::Identity],
) -> Result<Plaintext, Error> {
    let written = serde_json::to_string_pretty(&opened(text, identities)?);
    let written = written.map_err(|_| Error::Malformed)?;
    let mut ended = Zeroizing::new(String::with_capacity(written.len().saturating_add(1)));
    ended.push_str(&Zeroizing::new(written));
    ended.push('\n');
    Ok(Plaintext::new(ended))
}
