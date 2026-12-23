//! Age X25519 keys: a new one in the text form `age-keygen` writes, and a recipient read back.

use std::str::FromStr;

use bech32::{Bech32, Hrp};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::engine::error::Error;
use crate::engine::random;

/// The human-readable part of a secret key, which age writes in upper case.
const SECRET_PREFIX: &str = "age-secret-key-";

/// A generated identity: its secret key line, wiped on drop, and its public key.
pub struct NewIdentity {
    secret: Zeroizing<String>,
    recipient: String,
}

impl std::fmt::Debug for NewIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("NewIdentity(..)")
    }
}

impl Zeroize for NewIdentity {
    fn zeroize(&mut self) {
        self.secret.zeroize();
    }
}

impl ZeroizeOnDrop for NewIdentity {}

impl NewIdentity {
    /// The `AGE-SECRET-KEY-1...` line.
    #[must_use]
    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// The `age1...` public key.
    #[must_use]
    pub fn recipient(&self) -> &str {
        &self.recipient
    }
}

/// A new identity from the operating system's random bytes.
///
/// # Errors
///
/// Returns [`Error::Random`] when the operating system gives no random bytes.
pub fn generate_identity() -> Result<NewIdentity, Error> {
    let bytes = random::bytes::<32>()?;
    let prefix = Hrp::parse(SECRET_PREFIX).map_err(|_| Error::Random)?;
    let encoded = bech32::encode::<Bech32>(prefix, bytes.as_slice());
    let encoded = Zeroizing::new(encoded.map_err(|_| Error::Random)?);
    let secret = Zeroizing::new(encoded.to_uppercase());
    let parsed = age::x25519::Identity::from_str(&secret).map_err(|_| Error::Random)?;
    Ok(NewIdentity {
        recipient: parsed.to_public().to_string(),
        secret,
    })
}

/// The recipient in `text`, of the type `to_public` returns, which is not named because `age`
/// marks the X25519 recipient type as deprecated; SOPS files are encrypted to such keys.
pub(super) fn recipient_like<Key: FromStr>(
    text: &str,
    _to_public: fn(&age::x25519::Identity) -> Key,
) -> Result<Key, Error> {
    text.parse().map_err(|_| Error::Recipient)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_identity_is_a_secret_key_line_whose_recipient_age_derives() {
        let made = generate_identity().unwrap();
        assert!(made.secret().starts_with("AGE-SECRET-KEY-1"));
        assert!(made.recipient().starts_with("age1"));
        let parsed = age::x25519::Identity::from_str(made.secret()).unwrap();
        assert_eq!(parsed.to_public().to_string(), made.recipient());
    }

    #[test]
    fn two_identities_differ_and_hide_their_secret() {
        let mut made = generate_identity().unwrap();
        assert_ne!(made.secret(), generate_identity().unwrap().secret());
        assert_eq!(format!("{made:?}"), "NewIdentity(..)");
        made.zeroize();
        assert_eq!(made.secret(), "");
    }
}
