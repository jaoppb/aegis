//! The MAC of a file: the uppercase hex SHA-512 of the plaintext of every value, in order.

use sha2::{Digest, Sha512};

/// What `sops` hashes first when the MAC covers only the encrypted values, so that such a MAC
/// differs from one over every value.
const ENCRYPTED_ONLY_SEED: [u8; 32] = [
    0x8a, 0x3f, 0xd2, 0xad, 0x54, 0xce, 0x66, 0x52, 0x7b, 0x10, 0x34, 0xf3, 0xd1, 0x47, 0xbe, 0x0b,
    0x0b, 0x97, 0x5b, 0x3b, 0xf4, 0x4f, 0x72, 0xc6, 0xfd, 0xad, 0xec, 0x81, 0x76, 0xf2, 0x7d, 0x69,
];

/// Which values the MAC covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Coverage {
    All,
    EncryptedOnly,
}

/// A MAC being computed; the hasher wipes its state on drop.
pub(super) struct Mac {
    hasher: Sha512,
    coverage: Coverage,
}

impl std::fmt::Debug for Mac {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Mac(..)")
    }
}

impl Mac {
    pub(super) fn new(coverage: Coverage) -> Self {
        let mut hasher = Sha512::new();
        let seeded = coverage == Coverage::EncryptedOnly;
        seeded.then(|| hasher.update(ENCRYPTED_ONLY_SEED));
        Self { hasher, coverage }
    }

    /// The value of an encrypted entry.
    pub(super) fn encrypted(&mut self, text: &str) {
        self.hasher.update(text.as_bytes());
    }

    /// The value of an entry left in plaintext.
    pub(super) fn plain(&mut self, text: &str) {
        let covered = self.coverage == Coverage::All;
        covered.then(|| self.hasher.update(text.as_bytes()));
    }

    pub(super) fn hex(self) -> String {
        let digest = self.hasher.finalize();
        let nibbles = digest.iter();
        let nibbles = nibbles.flat_map(|byte| [byte.wrapping_shr(4), byte & 0x0F]);
        let digits = nibbles.filter_map(|nibble| char::from_digit(nibble.into(), 16));
        digits.map(|digit| digit.to_ascii_uppercase()).collect()
    }
}
