//! Everything behind the crate's public functions.

mod binary;
mod buffer;
mod data_key;
mod dotenv;
mod error;
mod flat;
mod flatten;
mod format;
mod identity;
mod ini;
mod mac;
mod metadata;
mod random;
mod seal;
mod sealed;
mod selection;
mod shamir;
mod tree;
mod unsealer;

pub use buffer::Plaintext;
pub use error::Error;
pub use format::Format;
pub use identity::{NewIdentity, generate_identity};

/// Decrypt `text`, a file of `format`, with the first of `identities` that opens its data key.
///
/// # Errors
///
/// Returns an [`Error`] for a file that is malformed, not encrypted to these identities, or whose
/// MAC does not match.
pub fn decrypt(
    text: &str,
    format: Format,
    identities: &[&dyn age::Identity],
) -> Result<Plaintext, Error> {
    match format {
        Format::Dotenv => dotenv::decrypt(text, identities),
        Format::Ini => ini::decrypt(text, identities),
        Format::Yaml => tree::decrypt_yaml(text, identities),
        Format::Json => tree::decrypt_json(text, identities),
        Format::Binary => binary::decrypt(text, identities),
    }
}

/// Encrypt the dotenv `plaintext` to `recipient`, recording `lastmodified` (RFC 3339) in the
/// metadata; `sops` reads the result.
///
/// # Errors
///
/// Returns an [`Error`] for a recipient that is not an age public key, a plaintext that is not
/// dotenv, or a failing random source.
pub fn encrypt_dotenv(
    plaintext: &str,
    recipient: &str,
    lastmodified: &str,
) -> Result<String, Error> {
    let recipient = identity::recipient_like(recipient, age::x25519::Identity::to_public)?;
    seal::encrypt(plaintext, &recipient, lastmodified)
}

/// Encrypt the whole of `plaintext` to `recipient` as one value, the binary format of `sops`,
/// recording `lastmodified` (RFC 3339) in the metadata.
///
/// # Errors
///
/// Returns an [`Error`] for a recipient that is not an age public key or a failing random source.
pub fn encrypt_binary(
    plaintext: &str,
    recipient: &str,
    lastmodified: &str,
) -> Result<String, Error> {
    let recipient = identity::recipient_like(recipient, age::x25519::Identity::to_public)?;
    binary::encrypt(plaintext, &recipient, lastmodified)
}
