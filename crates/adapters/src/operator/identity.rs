//! The age identity `aegis restore` decrypts archives with, read from a file on the operator's
//! machine. It is never printed, logged or sent anywhere.

use std::path::Path;

use age::x25519;
use zeroize::Zeroizing;

/// The prefix of an age secret key line.
const KEY_PREFIX: &str = "AGE-SECRET-KEY-";

/// The prefix of a post-quantum secret key line, which `age-keygen -pq` writes.
const POST_QUANTUM_PREFIX: &str = "AGE-SECRET-KEY-PQ-";

/// An identity file cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdentityError {
    /// The file cannot be read.
    #[error("cannot read the age identity file `{0}`")]
    Unreadable(String),
    /// The file holds no secret key.
    #[error("the age identity file holds no `AGE-SECRET-KEY-` line")]
    NoKey,
    /// A line is something else than a plain age secret key, such as a passphrase-protected or a
    /// plugin identity.
    #[error("only plain `AGE-SECRET-KEY-` identities are supported: no passphrase or plugin ones")]
    Unsupported,
    /// A line is a post-quantum secret key.
    #[error(
        "post-quantum age keys are not supported yet: generate a key with `age-keygen -pq=false`"
    )]
    PostQuantum,
}

/// The secret keys of an age identity file.
pub struct Identity {
    keys: Vec<x25519::Identity>,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Identity(..)")
    }
}

fn key_of(line: &str) -> Result<x25519::Identity, IdentityError> {
    if line.starts_with(POST_QUANTUM_PREFIX) {
        return Err(IdentityError::PostQuantum);
    }
    let supported = line.starts_with(KEY_PREFIX);
    let key = supported.then(|| line.parse::<x25519::Identity>().ok());
    key.flatten().ok_or(IdentityError::Unsupported)
}

fn as_identity(key: &x25519::Identity) -> &dyn age::Identity {
    key
}

impl Identity {
    /// The keys of identity file `text`: one per line, `#` comments and blank lines skipped.
    ///
    /// # Errors
    ///
    /// Returns an [`IdentityError`] for a line that is not a plain secret key, or a file with no
    /// key.
    pub fn parse(text: &str) -> Result<Self, IdentityError> {
        let lines = text.lines().map(str::trim);
        let keyed = lines.filter(|line| !line.is_empty() && !line.starts_with('#'));
        let keys: Result<Vec<_>, _> = keyed.map(key_of).collect();
        let keys = keys?;
        (!keys.is_empty())
            .then_some(Self { keys })
            .ok_or(IdentityError::NoKey)
    }

    /// Read the identity file at `path`.
    ///
    /// # Errors
    ///
    /// The same as [`Identity::parse`], and an [`IdentityError::Unreadable`] file.
    pub fn read(path: &Path) -> Result<Self, IdentityError> {
        let text = std::fs::read_to_string(path).map(Zeroizing::new);
        let unreadable = || IdentityError::Unreadable(path.display().to_string());
        Self::parse(&text.map_err(|_| unreadable())?)
    }

    /// The public key of each identity.
    #[must_use]
    pub fn recipients(&self) -> Vec<String> {
        let keys = self.keys.iter();
        keys.map(|key| key.to_public().to_string()).collect()
    }

    /// The keys, to try in turn.
    pub fn references(&self) -> impl Iterator<Item = &dyn age::Identity> {
        self.keys.iter().map(as_identity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh identity file, from the same `age-keygen` the backup tests use.
    fn generated() -> String {
        let made = std::process::Command::new("age-keygen")
            .arg("-pq=false")
            .output()
            .unwrap();
        String::from_utf8(made.stdout).unwrap()
    }

    #[test]
    fn a_file_with_comments_and_a_key_is_read() {
        assert!(Identity::parse(&generated()).is_ok());
    }

    #[test]
    fn a_file_without_a_key_is_refused() {
        let comment = Identity::parse("# only a comment\n").unwrap_err();
        assert_eq!(comment, IdentityError::NoKey);
        assert_eq!(Identity::parse("").unwrap_err(), IdentityError::NoKey);
    }

    #[test]
    fn a_line_that_is_not_a_plain_key_is_refused_without_echoing_it() {
        let refused = Identity::parse("AGE-PLUGIN-YUBIKEY-1ABC\n").unwrap_err();
        assert_eq!(refused, IdentityError::Unsupported);
        let junk = Identity::parse("AGE-SECRET-KEY-NOTAKEY\n").unwrap_err();
        assert!(!junk.to_string().contains("NOTAKEY"));
    }

    #[test]
    fn a_post_quantum_key_is_refused_as_not_supported_yet_without_echoing_it() {
        let refused = Identity::parse("AGE-SECRET-KEY-PQ-1NOTSHOWN\n").unwrap_err();
        assert_eq!(
            refused.to_string(),
            "post-quantum age keys are not supported yet: generate a key with `age-keygen -pq=false`"
        );
    }

    #[test]
    fn a_post_quantum_key_beside_a_classic_key_refuses_the_whole_file() {
        let text = format!("{}AGE-SECRET-KEY-PQ-1ABC\n", generated());
        let refused = Identity::parse(&text).unwrap_err();
        assert!(refused.to_string().starts_with("post-quantum"), "{refused}");
    }

    #[test]
    fn the_debug_form_hides_the_keys() {
        let identity = Identity::parse(&generated()).unwrap();
        assert_eq!(format!("{identity:?}"), "Identity(..)");
    }

    #[test]
    fn a_file_that_does_not_exist_is_unreadable() {
        let missing = Identity::read(Path::new("/nonexistent/aegis-key.txt")).unwrap_err();
        assert!(matches!(missing, IdentityError::Unreadable(_)));
    }
}
