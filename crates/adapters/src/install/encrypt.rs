//! Encrypts the controller's credentials to the host's age key, natively. The ciphertext is a
//! dotenv file that real `sops` reads; the plaintext never leaves this process.

use std::future::{Future, ready};

use aegis_application::{AgeRecipient, FileText, InstallError, Reason, SecretEncryptor};
use aegis_domain::Secret;

use super::timestamp;

/// The [`SecretEncryptor`] of `aegis install`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SopsEncrypt;

impl SopsEncrypt {
    /// Encrypt natively, dating each file with the system clock.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl SecretEncryptor for SopsEncrypt {
    fn encrypt(
        &self,
        plaintext: &Secret,
        recipient: &AgeRecipient,
    ) -> impl Future<Output = Result<FileText, InstallError>> + Send {
        let dated = timestamp::now();
        let sealed = aegis_sops::encrypt_dotenv(plaintext.expose(), recipient.as_str(), &dated);
        let sealed = sealed
            .map(FileText::new)
            .map_err(|failure| InstallError::Encrypt(Reason::new(&failure)));
        ready(sealed)
    }
}
