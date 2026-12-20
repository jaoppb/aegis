//! `POST /v1/webhooks`: a forge or a script says the repository changed, and the controller looks
//! at it now. The route is served on its own listener, outside the tailnet check, so the only
//! thing that admits a caller is the HMAC of the body under the shared secret.

use crate::api::documented::{Malformed, TooLarge, Unsigned};
use std::sync::Arc;

use aegis_api::version_1::{
    EVENT_HEADER, MAX_WEBHOOK_BYTES, ProblemKind, SIGNATURE_HEADER, WEBHOOKS_PATH,
};
use aegis_domain::Secret;
use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use sha2::Sha256;

use super::Shared;
use crate::api::extract::Whole;
use crate::api::refusal::{Refusal, malformed, method_not_allowed, no_such_route};

/// What the webhook route works with: the shared secret, the branch a push must be to and the
/// controller's state, whose poll loop it wakes.
pub(super) struct Hearing {
    secret: Secret,
    reference: String,
    shared: Arc<Shared>,
}

/// The routes that take webhooks, to be served on a listener of their own.
pub(super) fn routes(shared: Arc<Shared>, secret: Secret, branch: &str) -> Router {
    let hearing = Hearing {
        secret,
        reference: format!("refs/heads/{branch}"),
        shared,
    };
    Router::new()
        .route(WEBHOOKS_PATH, post(receive))
        .layer(DefaultBodyLimit::max(MAX_WEBHOOK_BYTES))
        .with_state(Arc::new(hearing))
        .fallback(|| async { no_such_route() })
        .method_not_allowed_fallback(|| async { method_not_allowed() })
}

/// The part of a GitHub push event that says which ref moved.
#[derive(Deserialize)]
struct Push {
    #[serde(rename = "ref")]
    reference: String,
}

#[utoipa::path(
    post,
    path = WEBHOOKS_PATH,
    operation_id = "receive_webhook",
    tag = "webhook",
    params(
        ("x-hub-signature-256" = String, Header, description = "The HMAC-SHA256 of the body under the shared secret."),
        ("x-github-event" = Option<String>, Header, description = "The kind of GitHub event."),
    ),
    request_body(content = String, content_type = "application/json"),
    responses(
        (status = 200, description = "A GitHub `ping` with a valid signature."),
        (status = 202, description = "Accepted: the controller looks at the repository now, or the event needs no look."),
        Malformed, Unsigned, TooLarge,
    ),
)]
pub(super) async fn receive(
    State(hearing): State<Arc<Hearing>>,
    headers: HeaderMap,
    body: Whole,
) -> Result<StatusCode, Refusal> {
    let body = body.into_inner();
    if !hearing.signed(&headers, &body) {
        return Err(unsigned());
    }
    match header(&headers, EVENT_HEADER) {
        Some("ping") => Ok(StatusCode::OK),
        Some("push") => hearing.pushed(&body),
        Some(_) => Ok(StatusCode::ACCEPTED),
        None => Ok(hearing.wake()),
    }
}

/// The refusal of a body that does not carry its HMAC under the shared secret.
fn unsigned() -> Refusal {
    Refusal::new(
        StatusCode::UNAUTHORIZED,
        ProblemKind::SignatureInvalid,
        &"the signature of the body is missing or wrong",
    )
}

impl Hearing {
    /// Whether the body carries the HMAC-SHA256 of itself under the secret.
    fn signed(&self, headers: &HeaderMap, body: &[u8]) -> bool {
        self.verdict(headers, body).is_some()
    }

    fn verdict(&self, headers: &HeaderMap, body: &[u8]) -> Option<()> {
        let sent = header(headers, SIGNATURE_HEADER).and_then(digest_of)?;
        let mut mac = Hmac::<Sha256>::new_from_slice(self.secret.expose().as_bytes()).ok()?;
        mac.update(body);
        mac.verify_slice(&sent).ok()
    }

    /// A push wakes the loop only when it moved the followed branch.
    fn pushed(&self, body: &[u8]) -> Result<StatusCode, Refusal> {
        match serde_json::from_slice::<Push>(body) {
            Ok(push) if push.reference == self.reference => Ok(self.wake()),
            Ok(_) => Ok(StatusCode::ACCEPTED),
            Err(_) => Err(malformed(&"the body is not a push event")),
        }
    }

    fn wake(&self) -> StatusCode {
        self.shared.memory.wake.notify_one();
        StatusCode::ACCEPTED
    }
}

fn header<'map>(headers: &'map HeaderMap, name: &str) -> Option<&'map str> {
    headers.get(name)?.to_str().ok()
}

/// The bytes of a `sha256=<hex>` signature.
fn digest_of(signature: &str) -> Option<Vec<u8>> {
    let digits: Vec<u32> = signature
        .strip_prefix("sha256=")?
        .chars()
        .map(|digit| digit.to_digit(16))
        .collect::<Option<_>>()?;
    let (pairs, rest) = digits.as_chunks::<2>();
    rest.is_empty().then_some(())?;
    pairs.iter().copied().map(byte_of).collect()
}

fn byte_of(pair: [u32; 2]) -> Option<u8> {
    let [high, low] = pair;
    let value = high.checked_mul(16)?.checked_add(low)?;
    u8::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_pair(byte: u8) -> String {
        format!("{byte:02x}")
    }

    fn sign(secret: &str, body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body);
        let hex: String = mac
            .finalize()
            .into_bytes()
            .into_iter()
            .map(hex_pair)
            .collect();
        format!("sha256={hex}")
    }

    fn hearing() -> Hearing {
        let hub = super::super::Hub::new(&[]).unwrap();
        Hearing {
            secret: Secret::new("s3cret"),
            reference: "refs/heads/main".to_owned(),
            shared: Arc::clone(&hub.shared),
        }
    }

    fn signed_with(signature: &str) -> bool {
        hearing().signed(&headed(signature), b"{}")
    }

    fn headed(signature: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(SIGNATURE_HEADER, signature.parse().unwrap());
        headers
    }

    #[test]
    fn a_body_signed_with_the_secret_is_signed() {
        let signature = sign("s3cret", b"{}");
        assert!(hearing().signed(&headed(&signature), b"{}"));
    }

    #[test]
    fn a_body_signed_with_another_secret_is_not_signed() {
        let signature = sign("other", b"{}");
        assert!(!hearing().signed(&headed(&signature), b"{}"));
    }

    #[test]
    fn a_tampered_body_is_not_signed() {
        let signature = sign("s3cret", b"{}");
        assert!(!hearing().signed(&headed(&signature), b"{ }"));
    }

    #[test]
    fn a_missing_header_is_not_signed() {
        assert!(!hearing().signed(&HeaderMap::new(), b"{}"));
    }

    #[test]
    fn a_malformed_signature_is_not_signed() {
        let malformed = [
            "",
            "sha256=",
            "sha256=zz",
            "sha256=abc",
            "sha1=abcd",
            "abcd",
        ];
        assert!(malformed.iter().all(|bad| !signed_with(bad)));
    }

    #[test]
    fn a_signature_of_another_digest_prefix_is_not_signed() {
        let signature = sign("s3cret", b"{}").replace("sha256=", "sha1=");
        assert!(!hearing().signed(&headed(&signature), b"{}"));
    }

    #[test]
    fn a_push_to_another_branch_is_ignored() {
        let status = hearing().pushed(br#"{"ref":"refs/heads/dev"}"#).unwrap();
        assert_eq!(status, StatusCode::ACCEPTED);
    }

    #[test]
    fn a_push_without_a_ref_is_a_bad_request() {
        let refusal = hearing().pushed(b"{}").unwrap_err();
        assert_eq!(refusal.problem().kind(), ProblemKind::MalformedRequest);
        assert_eq!(refusal.problem().status(), 400);
    }
}
