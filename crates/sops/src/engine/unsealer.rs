//! Opens the values of one file in document order and checks the MAC over them.

use zeroize::Zeroizing;

use crate::engine::data_key;
use crate::engine::error::Error;
use crate::engine::mac::Mac;
use crate::engine::metadata::{Checks, Metadata};
use crate::engine::sealed::{Clear, DataKey, Kind};

/// The state of one decryption.
#[derive(Debug)]
pub(super) struct Unsealer {
    key: DataKey,
    checks: Checks,
    mac: Mac,
}

/// The additional data of a value: its key path joined with `:`, with a trailing `:`.
pub(super) fn additional_data(path: &[String]) -> String {
    format!("{}:", path.join(":"))
}

impl Unsealer {
    /// Recover the data key of `metadata` with `identities`.
    pub(super) fn open(
        metadata: Metadata,
        identities: &[&dyn age::Identity],
    ) -> Result<Self, Error> {
        let key = data_key::recover(metadata.keys(), identities)?;
        let mac = Mac::new(metadata.coverage());
        let checks = metadata.into_checks();
        Ok(Self { key, checks, mac })
    }

    pub(super) fn encrypts(&self, path: &[String]) -> bool {
        self.checks.selection().encrypts(path)
    }

    /// The value at `path`, whose text in the file is `raw`.
    pub(super) fn value(&mut self, path: &[String], raw: &str) -> Result<Clear, Error> {
        match (self.encrypts(path), raw.is_empty()) {
            (false, _) => Ok(self.kept(raw)),
            (true, true) => Ok(Clear::string("")),
            (true, false) => self.unsealed(path, raw),
        }
    }

    /// A value left in plaintext.
    fn kept(&mut self, raw: &str) -> Clear {
        self.mac.plain(raw);
        Clear::string(raw)
    }

    fn unsealed(&mut self, path: &[String], raw: &str) -> Result<Clear, Error> {
        let clear = self.key.open(raw, &additional_data(path))?;
        let value = clear.kind() != Kind::Comment;
        value.then(|| self.mac.encrypted(clear.text()));
        Ok(clear)
    }

    /// A value the file leaves in plaintext that is not a string, as `sops` hashes it.
    pub(super) fn plain(&mut self, path: &[String], hashed: &str) -> Result<(), Error> {
        (!self.encrypts(path))
            .then_some(())
            .ok_or(Error::Malformed)?;
        self.mac.plain(hashed);
        Ok(())
    }

    /// A comment under `path`; one that does not open was never encrypted and is kept as it is.
    pub(super) fn comment(&self, path: &[String], raw: &str) -> Zeroizing<String> {
        let opened = self.key.open(raw, &additional_data(path));
        let selected = self.encrypts(path);
        let clear = opened.ok().filter(|_| selected);
        Zeroizing::new(clear.map_or_else(|| raw.to_owned(), |clear| clear.text().to_owned()))
    }

    /// Check the MAC of everything opened against the one the file records.
    pub(super) fn verify(self) -> Result<(), Error> {
        let seal = self.checks.seal();
        let recorded = self.key.open(seal.mac(), seal.lastmodified())?;
        (recorded.text() == self.mac.hex())
            .then_some(())
            .ok_or(Error::MacMismatch)
    }
}
