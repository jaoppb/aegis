//! A sealed value, `ENC[AES256_GCM,data:..,iv:..,tag:..,type:..]`, and the data key that opens it.

use aes_gcm::AesGcm;
use aes_gcm::aead::array::Array;
use aes_gcm::aead::consts::U32;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::aes::Aes256;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::engine::error::Error;
use crate::engine::random;

/// SOPS uses AES-256-GCM with a 32-byte nonce.
type Cipher = AesGcm<Aes256, U32>;

/// The type a sealed value was written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Str,
    Int,
    Float,
    Bool,
    Bytes,
    Comment,
    Time,
}

impl Kind {
    const fn name(self) -> &'static str {
        match self {
            Self::Str => "str",
            Self::Int => "int",
            Self::Float => "float",
            Self::Bool => "bool",
            Self::Bytes => "bytes",
            Self::Comment => "comment",
            Self::Time => "time",
        }
    }

    fn named(name: &str) -> Result<Self, Error> {
        let all = [
            Self::Str,
            Self::Int,
            Self::Float,
            Self::Bool,
            Self::Bytes,
            Self::Comment,
            Self::Time,
        ];
        let found = all.into_iter().find(|kind| kind.name() == name);
        found.ok_or(Error::Malformed)
    }
}

/// A value opened or about to be sealed: its type and its text, wiped on drop.
pub(super) struct Clear {
    kind: Kind,
    text: Zeroizing<String>,
}

impl std::fmt::Debug for Clear {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Clear(..)")
    }
}

impl Zeroize for Clear {
    fn zeroize(&mut self) {
        self.text.zeroize();
    }
}

impl ZeroizeOnDrop for Clear {}

impl Clear {
    pub(super) const fn new(kind: Kind, text: Zeroizing<String>) -> Self {
        Self { kind, text }
    }

    pub(super) fn string(text: &str) -> Self {
        Self::new(Kind::Str, Zeroizing::new(text.to_owned()))
    }

    pub(super) const fn kind(&self) -> Kind {
        self.kind
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }
}

/// The 32-byte key every value of a file is sealed with, wiped on drop.
pub(super) struct DataKey(Zeroizing<[u8; 32]>);

impl std::fmt::Debug for DataKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DataKey(..)")
    }
}

impl Zeroize for DataKey {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizeOnDrop for DataKey {}

fn decoded(text: &str) -> Result<Zeroizing<Vec<u8>>, Error> {
    let bytes = STANDARD.decode(text).map_err(|_| Error::Malformed)?;
    Ok(Zeroizing::new(bytes))
}

/// The four parts of a sealed value.
struct Parts<'text> {
    data: &'text str,
    nonce: &'text str,
    tag: &'text str,
    kind: &'text str,
}

fn parts(text: &str) -> Option<Parts<'_>> {
    let body = text.strip_prefix("ENC[AES256_GCM,data:")?;
    let body = body.strip_suffix(']')?;
    let (data, rest) = body.split_once(",iv:")?;
    let (nonce, rest) = rest.split_once(",tag:")?;
    let (tag, kind) = rest.split_once(",type:")?;
    Some(Parts {
        data,
        nonce,
        tag,
        kind,
    })
}

/// The ciphertext followed by the tag, as the cipher reads it.
fn ciphertext(parts: &Parts<'_>) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut joined = decoded(parts.data)?;
    let tag = decoded(parts.tag)?;
    joined.extend_from_slice(&tag);
    Ok(joined)
}

impl DataKey {
    /// The key from exactly 32 bytes.
    pub(super) fn from_slice(bytes: &[u8]) -> Result<Self, Error> {
        let mut key = Zeroizing::new([0_u8; 32]);
        (bytes.len() == key.len())
            .then_some(())
            .ok_or(Error::Malformed)?;
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    pub(super) fn generate() -> Result<Self, Error> {
        random::bytes().map(Self)
    }

    pub(super) fn bytes(&self) -> &[u8] {
        self.0.as_slice()
    }

    fn cipher(&self) -> Result<Cipher, Error> {
        Cipher::new_from_slice(self.bytes()).map_err(|_| Error::Malformed)
    }

    /// Open the sealed `text` with the additional data `aad`.
    pub(super) fn open(&self, text: &str, aad: &str) -> Result<Clear, Error> {
        let parts = parts(text).ok_or(Error::Malformed)?;
        let nonce = decoded(parts.nonce)?;
        let nonce = <&Array<u8, U32>>::try_from(nonce.as_slice()).map_err(|_| Error::Malformed)?;
        let message = ciphertext(&parts)?;
        let payload = Payload {
            msg: &message,
            aad: aad.as_bytes(),
        };
        let opened = self.cipher()?.decrypt(nonce, payload);
        let opened = Zeroizing::new(opened.map_err(|_| Error::MacMismatch)?);
        let text = std::str::from_utf8(&opened).map_err(|_| Error::Malformed)?;
        let text = Zeroizing::new(text.to_owned());
        Ok(Clear::new(Kind::named(parts.kind)?, text))
    }

    /// Seal `clear` with the additional data `aad`; an empty text stays empty, as `sops` leaves it.
    pub(super) fn seal(&self, clear: &Clear, aad: &str) -> Result<String, Error> {
        let filled = !clear.text().is_empty();
        let sealed = filled.then(|| self.sealed(clear, aad)).transpose()?;
        Ok(sealed.unwrap_or_default())
    }

    fn sealed(&self, clear: &Clear, aad: &str) -> Result<String, Error> {
        let nonce = random::bytes::<32>()?;
        let payload = Payload {
            msg: clear.text().as_bytes(),
            aad: aad.as_bytes(),
        };
        let fixed = <&Array<u8, U32>>::try_from(nonce.as_slice()).map_err(|_| Error::Random)?;
        let sealed = self.cipher()?.encrypt(fixed, payload);
        let sealed = sealed.map_err(|_| Error::Malformed)?;
        let split = sealed.len().checked_sub(16).ok_or(Error::Malformed)?;
        let (data, tag) = sealed.split_at_checked(split).ok_or(Error::Malformed)?;
        Ok(format!(
            "ENC[AES256_GCM,data:{},iv:{},tag:{},type:{}]",
            STANDARD.encode(data),
            STANDARD.encode(nonce.as_slice()),
            STANDARD.encode(tag),
            clear.kind().name()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_value_opens_to_its_text_and_type_only_with_the_same_additional_data() {
        let key = DataKey::generate().unwrap();
        let clear = Clear::new(Kind::Int, Zeroizing::new("42".to_owned()));
        let sealed = key.seal(&clear, "a:").unwrap();
        let opened = key.open(&sealed, "a:").unwrap();
        assert_eq!((opened.text(), opened.kind()), ("42", Kind::Int));
        assert_eq!(key.open(&sealed, "b:").unwrap_err(), Error::MacMismatch);
    }

    #[test]
    fn an_unknown_type_is_refused() {
        let key = DataKey::generate().unwrap();
        let sealed = key.seal(&Clear::string("x"), "a:").unwrap();
        let strange = sealed.replace("type:str", "type:blob");
        assert_eq!(key.open(&strange, "a:").unwrap_err(), Error::Malformed);
    }

    #[test]
    fn an_empty_text_stays_empty() {
        let key = DataKey::generate().unwrap();
        assert_eq!(key.seal(&Clear::string(""), "a:").unwrap(), "");
    }

    #[test]
    fn the_secret_types_hide_their_content_and_wipe_it() {
        let mut key = DataKey::from_slice(&[7; 32]).unwrap();
        assert_eq!(format!("{key:?}"), "DataKey(..)");
        key.zeroize();
        assert_eq!(key.bytes(), [0; 32]);
        let mut clear = Clear::string("hunter2");
        assert_eq!(format!("{clear:?}"), "Clear(..)");
        clear.zeroize();
        assert_eq!(clear.text(), "");
    }
}
