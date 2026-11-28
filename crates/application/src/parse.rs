//! The port that turns file contents into domain types, so wire formats stay in the adapters.

use std::fmt;

use aegis_domain::{ComposeSummary, KeyPath, Line, StackPolicy};

/// A file's contents could not be turned into domain types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The file uses a key the format has renamed or dropped.
    Renamed {
        /// The old key as written.
        old: String,
        /// What to write instead.
        new: String,
        /// Where the old key is, when known.
        line: Option<Line>,
    },
    /// The file declares a `version` this build does not read.
    UnsupportedVersion {
        /// The version as written.
        found: String,
        /// The versions this build reads, as text.
        supported: String,
        /// Where the `version` key is, when known.
        line: Option<Line>,
    },
    /// A value is rejected, with the key path it sits at and its line when known.
    InvalidValue {
        /// The key path from the top of the file, such as `nodes.sharefile.join[0]`.
        path: KeyPath,
        /// What was wrong.
        reason: String,
        /// Where the value is, when known.
        line: Option<Line>,
    },
    /// The file is malformed or holds an invalid value.
    Invalid(String),
    /// The file is malformed at a known line.
    InvalidAt {
        /// What was wrong.
        reason: String,
        /// Where.
        line: Line,
    },
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Renamed { old, new, .. } => write!(formatter, "`{old}` is renamed to {new}"),
            Self::UnsupportedVersion {
                found, supported, ..
            } => write!(
                formatter,
                "unsupported version {found}: supported versions are {supported}"
            ),
            Self::InvalidValue { path, reason, .. } => write!(formatter, "{path}: {reason}"),
            Self::Invalid(reason) | Self::InvalidAt { reason, .. } => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for ParseError {}

/// Parses the two files of a stack directory.
pub trait StackParser {
    /// Summarise the services and volumes of a `compose.yaml`.
    ///
    /// # Errors
    ///
    /// Returns a [`ParseError`] when `text` is not a valid compose file.
    fn parse_compose(&self, text: &str) -> Result<ComposeSummary, ParseError>;

    /// Read the policy of an `aegis.toml`.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Renamed`] for a key the format has renamed and
    /// [`ParseError::Invalid`] for an unknown key or any other malformed content.
    fn parse_policy(&self, text: &str) -> Result<StackPolicy, ParseError>;
}
