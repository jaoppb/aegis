//! The binary store: a whole file sealed as the one value `data` of a JSON document.

use serde_json::json;
use serde_norway::Value;
use zeroize::Zeroizing;

use crate::engine::buffer::Plaintext;
use crate::engine::error::Error;
use crate::engine::mac::{Coverage, Mac};
use crate::engine::seal::{VERSION, wrap};
use crate::engine::sealed::{Clear, DataKey};
use crate::engine::tree;
use crate::engine::unsealer::additional_data;

/// The key of the one value.
const DATA: &str = "data";

pub(super) fn decrypt(text: &str, identities: &[&dyn age::Identity]) -> Result<Plaintext, Error> {
    let mut document = tree::opened(text, identities)?;
    match document.get_mut(DATA).map(std::mem::take) {
        Some(Value::String(content)) => Ok(Plaintext::new(Zeroizing::new(content))),
        _ => Err(Error::Malformed),
    }
}

/// The sealed content, the sealed MAC over it and the wrapped data key.
struct Sealed {
    data: String,
    mac: String,
    wrapped: String,
}

impl Sealed {
    fn new(
        plaintext: &str,
        recipient: &dyn age::Recipient,
        lastmodified: &str,
    ) -> Result<Self, Error> {
        let key = DataKey::generate()?;
        let mut mac = Mac::new(Coverage::All);
        mac.encrypted(plaintext);
        Ok(Self {
            data: key.seal(
                &Clear::string(plaintext),
                &additional_data(&[DATA.to_owned()]),
            )?,
            mac: key.seal(&Clear::string(&mac.hex()), lastmodified)?,
            wrapped: wrap(&key, recipient)?,
        })
    }
}

/// Encrypt `plaintext` as one value to `recipient`, dated `lastmodified`.
pub(super) fn encrypt<Key>(
    plaintext: &str,
    recipient: &Key,
    lastmodified: &str,
) -> Result<String, Error>
where
    Key: age::Recipient + std::fmt::Display,
{
    let sealed = Sealed::new(plaintext, recipient, lastmodified)?;
    let document = json!({
        DATA: sealed.data,
        "sops": {
            "age": [{"recipient": recipient.to_string(), "enc": sealed.wrapped}],
            "lastmodified": lastmodified,
            "mac": sealed.mac,
            "version": VERSION,
        },
    });
    let written = serde_json::to_string_pretty(&document).map_err(|_| Error::Malformed)?;
    Ok(written + "\n")
}
