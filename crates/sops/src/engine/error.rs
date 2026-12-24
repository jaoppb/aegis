//! Why a file could not be decrypted or encrypted. No message holds a key or a value.

/// A file cannot be decrypted or encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The file is not a SOPS file that can be read.
    #[error("the file is not a readable SOPS file")]
    Malformed,
    /// None of the identities opens the data key.
    #[error("the file is not encrypted to this key")]
    NotForThisKey,
    /// Too few key groups could be opened.
    #[error("the file needs more key groups than these keys open")]
    ThresholdNotMet,
    /// The content does not match the MAC.
    #[error("the MAC of the file does not match its content")]
    MacMismatch,
    /// A value is not UTF-8 text.
    #[error("the content is not UTF-8 text")]
    NotText,
    /// The recipient is not an age public key.
    #[error("the recipient is not an age public key")]
    Recipient,
    /// The operating system gave no random bytes.
    #[error("the operating system gave no random bytes")]
    Random,
}
