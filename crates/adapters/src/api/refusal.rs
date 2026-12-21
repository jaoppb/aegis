//! The answer of a refused request: an RFC 9457 problem body with a closed kind.

use std::fmt::Display;
use std::time::Duration;

use aegis_api::version_1::{PROBLEM_JSON, Problem, ProblemKind};
use aegis_application::{Exceeded, Misplaced, TagError, TailnetCause};
use aegis_domain::ValueError;
use axum::http::header::{CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

/// A text that may be the `detail` of a problem: a fixed text, or the message of one of Aegis's
/// own closed errors, which holds nothing but what the caller sent.
///
/// The errors that wrap the text of `tailscale`, `sops`, `docker` or `git` do not implement it,
/// so their text cannot reach a body.
pub(super) trait Stated: Display {}

impl Stated for &'static str {}
impl Stated for ValueError {}
impl Stated for TagError {}
impl Stated for Misplaced {}
impl Stated for Exceeded {}

/// A refused request: the problem to answer and, for a request that may be repeated later, how
/// long to wait.
#[derive(Debug)]
pub(super) struct Refusal {
    problem: Problem,
    retry_after: Option<Duration>,
}

/// The phrase of `status`, the `title` of its problems.
fn title_of(status: StatusCode) -> &'static str {
    status.canonical_reason().unwrap_or_default()
}

impl Refusal {
    /// A refusal of `kind`, answered with `status`, that says `detail`.
    pub(super) fn new(status: StatusCode, kind: ProblemKind, detail: &impl Stated) -> Self {
        let problem = Problem::new(status.as_u16(), title_of(status), kind);
        Self {
            problem: problem.saying(&detail.to_string()),
            retry_after: None,
        }
    }

    /// The refusal another server already answered with `problem`, passed on as it is.
    pub(super) const fn relayed(problem: Problem) -> Self {
        Self {
            problem,
            retry_after: None,
        }
    }

    /// The same refusal, which asks the caller to wait `wait` before it asks again.
    pub(super) fn retry_after(self, wait: Duration) -> Self {
        Self {
            retry_after: Some(wait),
            ..self
        }
    }

    /// The problem the refusal answers.
    #[cfg(test)]
    pub(super) const fn problem(&self) -> &Problem {
        &self.problem
    }

    /// The status the refusal is answered with; a status no server may send reads as a fault.
    fn status(&self) -> StatusCode {
        StatusCode::from_u16(self.problem.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }
}

/// The caller's role is not admitted on the route.
pub(super) fn not_admitted() -> Refusal {
    let detail = "the caller is not admitted on this route";
    Refusal::new(StatusCode::FORBIDDEN, ProblemKind::NotAdmitted, &detail)
}

/// An operator's request names a `Host` that is not the controller's own. The detail never repeats
/// the received `Host` nor the accepted names.
pub(super) fn misdirected() -> Refusal {
    let detail = "the Host of the request is not a name of this controller";
    Refusal::new(
        StatusCode::MISDIRECTED_REQUEST,
        ProblemKind::Misdirected,
        &detail,
    )
}

/// An operator's unsafe request that a page of another origin made.
pub(super) fn foreign_origin() -> Refusal {
    let detail = "the Origin of the request is not this controller";
    Refusal::new(StatusCode::FORBIDDEN, ProblemKind::ForeignOrigin, &detail)
}

/// The controller could not read its own names, so it cannot tell a foreign `Host`.
pub(super) fn own_name_unavailable() -> Refusal {
    let detail = "the controller cannot read its own names to check the Host";
    Refusal::new(
        StatusCode::SERVICE_UNAVAILABLE,
        ProblemKind::OwnNameUnavailable,
        &detail,
    )
}

const fn tailnet_kind(cause: TailnetCause) -> ProblemKind {
    match cause {
        TailnetCause::TagDenied => ProblemKind::TailnetTagDenied,
        TailnetCause::ScopeMissing => ProblemKind::TailnetScopeMissing,
        TailnetCause::CredentialsRejected => ProblemKind::TailnetCredentialsRejected,
        TailnetCause::RateLimited => ProblemKind::TailnetRateLimited,
        TailnetCause::Unavailable => ProblemKind::TailnetUnavailable,
        TailnetCause::Other => ProblemKind::TailnetFailed,
    }
}

/// The fixed sentence of a failed call to Tailscale: what to check and where. What Tailscale
/// answered is never part of it.
const fn tailnet_sentence(cause: TailnetCause) -> &'static str {
    match cause {
        TailnetCause::TagDenied => {
            "Tailscale refused: the OAuth client may not use that tag, see tagOwners in docs/tailscale-acl.md"
        }
        TailnetCause::ScopeMissing => {
            "Tailscale refused: the OAuth client lacks a scope the call needs, see docs/tailscale-acl.md"
        }
        TailnetCause::CredentialsRejected => {
            "Tailscale rejected the OAuth credentials of the controller, see docs/tailscale-acl.md"
        }
        TailnetCause::RateLimited => {
            "Tailscale's own rate limit was reached, not Aegis's; retry later"
        }
        TailnetCause::Unavailable => "Tailscale could not be reached or failed",
        TailnetCause::Other => "Tailscale refused the call or could not be reached",
    }
}

/// A call to Tailscale failed for `cause`: a `502` of the closed kind that names it.
pub(super) fn tailnet_failed(cause: TailnetCause) -> Refusal {
    let detail = tailnet_sentence(cause);
    Refusal::new(StatusCode::BAD_GATEWAY, tailnet_kind(cause), &detail)
}

/// A fault of the server, described by the fixed text `detail`.
pub(super) fn internal(detail: &'static str) -> Refusal {
    Refusal::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        ProblemKind::Internal,
        &detail,
    )
}

/// A request that is not what the route takes, for the reason `detail`.
pub(super) fn malformed(detail: &impl Stated) -> Refusal {
    Refusal::new(
        StatusCode::BAD_REQUEST,
        ProblemKind::MalformedRequest,
        detail,
    )
}

/// The controller has no agent for the host a request names.
pub(super) fn no_such_host() -> Refusal {
    let detail = "the controller has no agent for the host";
    Refusal::new(StatusCode::NOT_FOUND, ProblemKind::NoSuchHost, &detail)
}

/// The answer to a path no route has.
pub(super) fn no_such_route() -> Refusal {
    let detail = "no route has that path";
    Refusal::new(StatusCode::NOT_FOUND, ProblemKind::NoSuchRoute, &detail)
}

/// The answer to a method the route of a path does not take.
pub(super) fn method_not_allowed() -> Refusal {
    let detail = "the route does not take that method";
    Refusal::new(
        StatusCode::METHOD_NOT_ALLOWED,
        ProblemKind::MethodNotAllowed,
        &detail,
    )
}

/// Whole seconds, rounded up, as the `Retry-After` header counts them.
fn seconds_of(wait: Duration) -> u64 {
    let rounding = u64::from(wait.subsec_nanos() != 0);
    wait.as_secs().saturating_add(rounding)
}

fn waiting(response: Response, wait: Duration) -> Response {
    let mut response = response;
    let seconds = HeaderValue::from(seconds_of(wait));
    response.headers_mut().insert(RETRY_AFTER, seconds);
    response
}

/// `problem` as the body of an answer. A problem that cannot be written (none can: it holds only
/// text and numbers) leaves the body empty and the status standing.
fn body_of(problem: &Problem) -> String {
    serde_json::to_string(problem).unwrap_or_default()
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let media = [(CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON))];
        let response = (self.status(), media, body_of(&self.problem)).into_response();
        match self.retry_after {
            Some(wait) => waiting(response, wait),
            None => response,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_is_rounded_up_to_whole_seconds() {
        assert_eq!(seconds_of(Duration::from_millis(1200)), 2);
        assert_eq!(seconds_of(Duration::from_secs(3)), 3);
        assert_eq!(seconds_of(Duration::ZERO), 0);
    }

    #[test]
    fn a_refusal_answers_a_problem_with_its_status_and_kind() {
        let refusal = Refusal::new(StatusCode::CONFLICT, ProblemKind::NotReady, &"not yet");
        let problem = refusal.problem().clone();
        assert_eq!(problem.kind(), ProblemKind::NotReady);
        assert_eq!(problem.title(), "Conflict");
        assert_eq!(problem.detail(), "not yet");
        let response = refusal.into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(response.headers()[CONTENT_TYPE], PROBLEM_JSON);
    }

    #[test]
    fn the_body_of_a_refusal_is_its_problem() {
        let refusal = Refusal::new(StatusCode::CONFLICT, ProblemKind::NotReady, &"not yet");
        let read: Problem = serde_json::from_str(&body_of(refusal.problem())).unwrap();
        assert_eq!(&read, refusal.problem());
    }

    #[test]
    fn a_refusal_that_asks_to_wait_keeps_the_retry_after_header() {
        let refusal = Refusal::new(StatusCode::CONFLICT, ProblemKind::Busy, &"busy");
        let response = refusal.retry_after(Duration::from_secs(30)).into_response();
        assert_eq!(response.headers()[RETRY_AFTER], "30");
        assert_eq!(response.headers()[CONTENT_TYPE], PROBLEM_JSON);
    }

    #[test]
    fn a_relayed_problem_is_answered_as_it_came() {
        let sent = Problem::new(409, "Conflict", ProblemKind::SafetyKept).saying("kept");
        let refusal = Refusal::relayed(sent.clone());
        assert_eq!(refusal.problem(), &sent);
        assert_eq!(refusal.into_response().status(), StatusCode::CONFLICT);
    }

    #[test]
    fn a_relayed_problem_with_no_real_status_is_a_fault() {
        let odd = Problem::new(42, "", ProblemKind::Unknown);
        let status = Refusal::relayed(odd).into_response().status();
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    }
}
