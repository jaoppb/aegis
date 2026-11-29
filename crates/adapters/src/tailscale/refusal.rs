//! The reason Aegis reports for a request Tailscale refused.

use aegis_application::Reason;
use reqwest::StatusCode;

use super::credentials::ClientSecret;
use super::wire::ErrorReply;

/// The most characters of the API's message that an error carries.
const MAX_MESSAGE_CHARS: usize = 200;

/// Shown instead of a message that holds, or may hold, key material.
const WITHHELD: &str = "(message withheld: it may hold a secret)";

/// What marks a Tailscale key, whether an auth key or an OAuth client secret.
const KEY_PREFIX: &str = "tskey-";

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
    /// replaced whole when it holds a secret, and is cut and cleaned of control characters.
    pub(super) fn reason(&self, body: &[u8]) -> Reason {
        let reply = serde_json::from_slice::<ErrorReply>(body);
        reply.map_or_else(|_| Reason::new(&self.status), |found| self.described(found))
    }

    fn described(&self, reply: ErrorReply) -> Reason {
        let message = reply.into_message();
        Reason::new(&format!("{}: {}", self.status, self.shown(&message)))
    }

    fn shown(&self, message: &str) -> String {
        shown(self, message)
    }

    fn holds_secret(&self, message: &str) -> bool {
        let exposed = self.secret.expose();
        message.contains(KEY_PREFIX) || (!exposed.is_empty() && message.contains(exposed))
    }
}

/// `message` cut to the limit, with an ellipsis when it was cut, and each control character
/// (a line break could forge a log line) turned into a space.
fn bounded(message: &str) -> String {
    let cut = message.chars().nth(MAX_MESSAGE_CHARS).is_some();
    let kept = message.chars().take(MAX_MESSAGE_CHARS).map(printable);
    kept.chain(cut.then_some('…')).collect()
}

const fn printable(character: char) -> char {
    if character.is_control() {
        return ' ';
    }
    character
}

fn shown(refusal: &Refusal<'_>, message: &str) -> String {
    if refusal.holds_secret(message) {
        return WITHHELD.to_owned();
    }
    bounded(message)
}
