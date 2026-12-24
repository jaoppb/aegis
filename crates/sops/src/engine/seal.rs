//! Encrypts a dotenv file to one age recipient, as `sops` writes it.

use std::io::Write;

use age::armor::{ArmoredWriter, Format as Armor};
use zeroize::Zeroizing;

use crate::engine::dotenv::{Line, PREFIX, parse};
use crate::engine::error::Error;
use crate::engine::mac::{Coverage, Mac};
use crate::engine::sealed::{Clear, DataKey, Kind};
use crate::engine::unsealer::additional_data;

/// The version of the format written.
pub(super) const VERSION: &str = "3.13.3";

/// The suffix of the keys left in plaintext.
const UNENCRYPTED: &str = "_unencrypted";

/// The state of one encryption.
struct Sealer {
    key: DataKey,
    mac: Mac,
    out: String,
}

impl Sealer {
    fn comment(&mut self, comment: &str) -> Result<(), Error> {
        let clear = Clear::new(Kind::Comment, Zeroizing::new(comment.to_owned()));
        let sealed = self.key.seal(&clear, &additional_data(&[]))?;
        self.out.extend(["#", &sealed, "\n"]);
        Ok(())
    }

    fn entry(&mut self, key: &str, value: &str) -> Result<(), Error> {
        (!key.starts_with(PREFIX))
            .then_some(())
            .ok_or(Error::Malformed)?;
        self.mac.encrypted(value);
        let written = self.written(key, value)?;
        self.out.extend([key, "=", &written, "\n"]);
        Ok(())
    }

    fn written(&self, key: &str, value: &str) -> Result<String, Error> {
        let plain = key.ends_with(UNENCRYPTED);
        let kept = plain.then(|| Ok(value.replace('\n', "\\n")));
        let aad = additional_data(&[key.to_owned()]);
        kept.unwrap_or_else(|| self.key.seal(&Clear::string(value), &aad))
    }

    fn line(&mut self, line: &Line) -> Result<(), Error> {
        match line {
            Line::Comment(comment) => self.comment(comment),
            Line::Entry { key, value } => self.entry(key, value),
        }
    }

    /// The file, with its metadata.
    fn finish<Key>(self, stamp: &Stamp<'_, Key>) -> Result<String, Error>
    where
        Key: age::Recipient + std::fmt::Display,
    {
        let mac = self
            .key
            .seal(&Clear::string(&self.mac.hex()), stamp.lastmodified)?;
        let wrapped = wrap(&self.key, stamp.recipient)?.replace('\n', "\\n");
        let metadata = [
            ("age__list_0__map_enc", wrapped.as_str()),
            ("age__list_0__map_recipient", &stamp.recipient.to_string()),
            ("lastmodified", stamp.lastmodified),
            ("mac", &mac),
            ("unencrypted_suffix", UNENCRYPTED),
            ("version", VERSION),
        ];
        let lines = metadata.map(|(name, value)| format!("{PREFIX}{name}={value}\n"));
        Ok(self.out + &lines.concat())
    }
}

/// Who a file is encrypted to and when.
struct Stamp<'text, Key> {
    recipient: &'text Key,
    lastmodified: &'text str,
}

/// The data key, age-encrypted to `recipient` and ASCII armored.
pub(super) fn wrap(key: &DataKey, recipient: &dyn age::Recipient) -> Result<String, Error> {
    let recipients = std::iter::once(recipient);
    let encryptor = age::Encryptor::with_recipients(recipients).map_err(|_| Error::Recipient)?;
    let failed = |_: std::io::Error| Error::Random;
    let armored = ArmoredWriter::wrap_output(Vec::new(), Armor::AsciiArmor).map_err(failed)?;
    let mut writer = encryptor.wrap_output(armored).map_err(failed)?;
    writer.write_all(key.bytes()).map_err(failed)?;
    let armored = writer.finish().and_then(ArmoredWriter::finish);
    String::from_utf8(armored.map_err(failed)?).map_err(|_| Error::Malformed)
}

/// Encrypt the dotenv `plaintext` to `recipient`, dated `lastmodified`.
pub(super) fn encrypt<Key>(
    plaintext: &str,
    recipient: &Key,
    lastmodified: &str,
) -> Result<String, Error>
where
    Key: age::Recipient + std::fmt::Display,
{
    let lines = parse(plaintext)?;
    let mut sealer = Sealer {
        key: DataKey::generate()?,
        mac: Mac::new(Coverage::All),
        out: String::new(),
    };
    lines.iter().try_for_each(|line| sealer.line(line))?;
    let stamp = Stamp {
        recipient,
        lastmodified,
    };
    sealer.finish(&stamp)
}
