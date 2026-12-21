//! The reason Aegis reports for a request Tailscale refused.

use aegis_application::{Reason, TailnetCause, TailnetError};
use reqwest::StatusCode;

use super::credentials::ClientSecret;
use super::wire::ErrorReply;

/// The most characters of the API's message that an error carries.
const MAX_MESSAGE_CHARS: usize = 200;

/// Shown instead of a message that holds, or may hold, key material.
const WITHHELD: &str = "(message withheld: it may hold a secret)";

/// What marks a Tailscale key, whether an auth key or an OAuth client secret.
const KEY_PREFIX: &str = "tskey-";

/// Which call of the API a refusal answers: the exchange of the credentials for a token, or the
/// call the token was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// The OAuth client-credentials exchange.
    Token,
    /// Any other call.
    Call,
}

/// The wording of a `403` that says the OAuth client may not use a tag. It is read only to choose
/// the kind, and the message is dropped.
const TAG_MARKER: &str = "tag";

/// A refused request: its status, and the secret that must never reach an error.
pub(super) struct Refusal<'secret> {
    status: StatusCode,
    secret: &'secret ClientSecret,
}

impl<'secret> Refusal<'secret> {
    pub(super) const fn new(status: StatusCode, secret: &'secret ClientSecret) -> Self {
        Self { status, secret }
    }

    /// The status, then the `message` of the answer `body` when it has one. The message is
    /// replaced whole when it holds a secret, and is cut and cleaned of unprintable characters.
    pub(super) fn reason(&self, body: &[u8]) -> Reason {
        let reply = serde_json::from_slice::<ErrorReply>(body).ok();
        reply.and_then(ErrorReply::into_message).map_or_else(
            || Reason::new(&self.status),
            |message| self.described(&message),
        )
    }

    /// The error for the refusal at `step`: a closed cause chosen by the status (and, for a `403`,
    /// by whether the message talks of a tag), or the bounded message when the status fits no
    /// cause. The text is never kept in a classified error.
    pub(super) fn error(&self, step: Step, body: &[u8]) -> TailnetError {
        match self.cause(step, body) {
            Some(cause) => TailnetError::Refused(cause),
            None => TailnetError::Rejected(self.reason(body)),
        }
    }

    fn cause(&self, step: Step, body: &[u8]) -> Option<TailnetCause> {
        let status = self.status;
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Some(TailnetCause::RateLimited);
        }
        if status.is_server_error() {
            return Some(TailnetCause::Unavailable);
        }
        match (step, status) {
            (Step::Token, status) if status.is_client_error() => {
                Some(TailnetCause::CredentialsRejected)
            }
            (Step::Call, StatusCode::UNAUTHORIZED) => Some(TailnetCause::CredentialsRejected),
            (Step::Call, StatusCode::FORBIDDEN) => Some(self.forbidden(body)),
            _ => None,
        }
    }

    fn forbidden(&self, body: &[u8]) -> TailnetCause {
        let reply = serde_json::from_slice::<ErrorReply>(body).ok();
        let message = reply.and_then(ErrorReply::into_message).unwrap_or_default();
        if message.to_lowercase().contains(TAG_MARKER) {
            return TailnetCause::TagDenied;
        }
        TailnetCause::ScopeMissing
    }

    fn described(&self, message: &str) -> Reason {
        Reason::new(&format!("{}: {}", self.status, shown(self, message)))
    }

    fn holds_secret(&self, message: &str) -> bool {
        let exposed = self.secret.expose();
        message.to_lowercase().contains(KEY_PREFIX)
            || (!exposed.is_empty() && message.contains(exposed))
    }
}

/// `message` cut to the limit, with an ellipsis when it was cut, and each unprintable
/// character turned into a space.
fn bounded(message: &str) -> String {
    let cut = message.chars().nth(MAX_MESSAGE_CHARS).is_some();
    let kept = message.chars().take(MAX_MESSAGE_CHARS).map(printable);
    kept.chain(cut.then_some('…')).collect()
}

/// Keep letters, digits, ASCII punctuation and spaces. Anything else (control characters, line
/// separators, bidirectional overrides) could split or reorder a log line.
fn printable(character: char) -> char {
    let plain = character.is_alphanumeric() || character.is_ascii_punctuation();
    if plain || character == ' ' {
        return character;
    }
    ' '
}

fn shown(refusal: &Refusal<'_>, message: &str) -> String {
    if refusal.holds_secret(message) {
        return WITHHELD.to_owned();
    }
    bounded(message)
}
