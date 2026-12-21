//! Compose text with its values taken out, so a stack's file can be shown without a secret.
//!
//! A compose file of an Aegis repository carries no secret by convention (secrets are SOPS
//! files), but nothing stops a person writing `DB_PASSWORD: hunter2` under `environment:`. The
//! diff route of the controller shows compose text to a browser, so it shows it through
//! [`redacted`]: every value of an `environment` or a `build.args` entry becomes
//! [`REDACTED`], except a bare reference to a variable (`${NAME}`, `$NAME`), which names a value
//! and holds none. The keys, the structure and every other field stay.

use aegis_api::version_1::REDACTED;
use serde_norway::{Mapping, Value};

/// The keys whose entries are values a person typed: `environment` of a service, `args` of a
/// build, at any depth.
const HIDDEN: [&str; 2] = ["environment", "args"];

/// `text` with every `environment` and `build.args` value replaced by [`REDACTED`], written out
/// again from the parsed YAML (comments and the original layout are lost).
///
/// # Errors
///
/// Returns the parse error when `text` is not YAML; the caller shows nothing then, because text
/// that cannot be read cannot be shown safely.
pub fn redacted(text: &str) -> Result<String, serde_norway::Error> {
    let mut document: Value = serde_norway::from_str(text)?;
    scrub(&mut document);
    serde_norway::to_string(&document)
}

fn scrub(value: &mut Value) {
    match value {
        Value::Mapping(entries) => scrub_entries(entries),
        Value::Sequence(items) => items.iter_mut().for_each(scrub),
        _ => {}
    }
}

fn scrub_entries(entries: &mut Mapping) {
    for (key, value) in entries.iter_mut() {
        match key.as_str() {
            Some(name) if HIDDEN.contains(&name) => hide(value),
            _ => scrub(value),
        }
    }
}

fn hide(value: &mut Value) {
    match value {
        Value::Mapping(entries) => entries.iter_mut().for_each(|(_, each)| hide_value(each)),
        Value::Sequence(items) => items.iter_mut().for_each(hide_entry),
        _ => {}
    }
}

fn hide_value(value: &mut Value) {
    let keep = match value {
        Value::Null => true,
        Value::String(text) => is_reference(text),
        _ => false,
    };
    if !keep {
        *value = Value::String(REDACTED.to_owned());
    }
}

/// A list entry `NAME=value` keeps its name; a bare `NAME` takes its value from the shell.
fn hide_entry(entry: &mut Value) {
    let Value::String(text) = entry else {
        return;
    };
    let Some((name, value)) = text.split_once('=') else {
        return;
    };
    if !is_reference(value) {
        *text = format!("{name}={REDACTED}");
    }
}

/// Whether `text` is nothing but a reference to a variable: `${...}` or `$NAME`.
fn is_reference(text: &str) -> bool {
    let braced = text
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
        .is_some_and(|inner| !inner.contains(['$', '{', '}']));
    let bare = text.strip_prefix('$').is_some_and(|name| {
        !name.is_empty()
            && name
                .chars()
                .all(|letter| letter.is_ascii_alphanumeric() || letter == '_')
    });
    braced || bare
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_under_environment_is_replaced_in_both_forms() {
        let text = "services:\n  web:\n    image: web:1\n    environment:\n      PASSWORD: hunter2\n      PORT: 8080\n  db:\n    environment:\n      - TOKEN=abc=def\n      - EMPTY=\n";
        let shown = redacted(text).unwrap();
        assert!(!shown.contains("hunter2"));
        assert!(!shown.contains("8080"));
        assert!(!shown.contains("abc"));
        assert!(shown.contains("PASSWORD: <redacted>"));
        assert!(shown.contains("TOKEN=<redacted>"));
        assert!(shown.contains("image: web:1"));
    }

    #[test]
    fn a_build_argument_is_replaced() {
        let text = "services:\n  web:\n    build:\n      context: .\n      args:\n        NPM_TOKEN: secret\n";
        let shown = redacted(text).unwrap();
        assert!(!shown.contains("secret"));
        assert!(shown.contains("context: ."));
    }

    /// `${name}`, written without a formatting-looking literal.
    fn braced(name: &str) -> String {
        format!("${{{name}}}")
    }

    #[test]
    fn a_bare_reference_to_a_variable_stays() {
        let (first, third) = (braced("A"), braced("C:-fallback"));
        let text = format!(
            "services:\n  web:\n    environment:\n      A: {first}\n      B: $B\n      C: {third}\n      D: prefix-{first}\n      E:\n"
        );
        let shown = redacted(&text).unwrap();
        assert!(shown.contains(&format!("A: {first}")));
        assert!(shown.contains("B: $B"));
        assert!(shown.contains(&format!("C: {third}")));
        assert!(shown.contains("D: <redacted>"));
    }

    #[test]
    fn text_that_is_not_yaml_is_an_error() {
        assert!(redacted("services: [unclosed").is_err());
    }
}
