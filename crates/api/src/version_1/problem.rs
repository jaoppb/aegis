//! The body of every error either server answers: an RFC 9457 problem with a closed `kind`.
//!
//! ```json
//! {"type": "about:blank", "title": "Conflict", "status": 409, "detail": "no commit has loaded yet", "kind": "not_ready"}
//! ```
//!
//! A client ignores the members it does not know and reads a `kind` it does not know as
//! [`ProblemKind::Unknown`], so a new kind or a new member is an additive change.

use std::fmt;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The media type of a [`Problem`].
pub const PROBLEM_JSON: &str = "application/problem+json";

/// The `type` of every problem: the meaning is in `kind`, not in a URI.
const ABOUT_BLANK: &str = "about:blank";

/// Why a request was refused: one kind per reason a client could act on differently, named for
/// the cause and never for the status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    /// The caller's role is not admitted on the route (`403`).
    NotAdmitted,
    /// The caller could not be identified, because the whois lookup failed (`503`).
    IdentityUnavailable,
    /// An operator's request names a `Host` that is not the controller's own name or address
    /// (`421`).
    Misdirected,
    /// An operator's `POST`, `PUT` or `DELETE` comes from a page of another origin (`403`).
    ForeignOrigin,
    /// The controller could not read its own names, so it cannot check a `Host` (`503`).
    OwnNameUnavailable,
    /// The caller is the agent of no host, or of another host than the request names (`403`).
    WrongHost,
    /// The body, path, query or a header is not what the route takes (`400`, `415`, `422`).
    MalformedRequest,
    /// The body is over the route's limit (`413`).
    TooLarge,
    /// No route has that path (`404`).
    NoSuchRoute,
    /// The route does not take that method (`405`).
    MethodNotAllowed,
    /// A fault of the server (`500`).
    Internal,
    /// No commit has loaded yet (`409`, `503`).
    NotReady,
    /// The newest commit cannot be read (`409`).
    CommitUnreadable,
    /// The repository could not be fetched (`502`).
    RepositoryUnreachable,
    /// The controller has no agent for the host (`404`).
    NoSuchHost,
    /// Neither the target commit nor the host's report has the stack (`404`).
    NoSuchStack,
    /// Too many keys were minted in the window (`429`).
    RateLimited,
    /// The desired state does not place that node on the host (`403`).
    NotPlaced,
    /// The tags asked for are not the tags of the node (`403`).
    WrongTags,
    /// A tag asked for may not be put on a stack's node (`403`).
    TagNotAllowed,
    /// The desired state does not let the host delete that node (`403`).
    NotPurged,
    /// Several nodes share the hostname, so none was deleted (`409`).
    AmbiguousNode,
    /// Tailscale refused the call for a reason that fits none of the closed `tailnet_*` kinds
    /// (`502`).
    TailnetFailed,
    /// The OAuth client may not put the tag on a node: check `tagOwners` (`502`).
    TailnetTagDenied,
    /// The OAuth client lacks a scope the call needs (`502`).
    TailnetScopeMissing,
    /// Tailscale rejected the OAuth credentials, or they expired (`502`).
    TailnetCredentialsRejected,
    /// Tailscale's own rate limit was reached (`502`).
    TailnetRateLimited,
    /// Tailscale could not be reached or failed (`502`).
    TailnetUnavailable,
    /// A call the controller relayed to an agent failed (`502`).
    AgentFailed,
    /// The agent's checkout could not move to the commit (`502`).
    CheckoutFailed,
    /// The webhook's signature is missing or wrong (`401`).
    SignatureInvalid,
    /// The stack does not declare that volume for backups (`404`).
    NoSuchVolume,
    /// The volume has no such archive (`404`).
    NoSuchArchive,
    /// The project has no marker to clear (`404`).
    NoSuchMarker,
    /// The agent serves another host than the request names (`404`).
    OtherHost,
    /// The agent is busy with a reconcile, a backup or a restore (`409`, with `Retry-After`).
    Busy,
    /// The safety volume of an earlier restore is still there (`409`).
    SafetyKept,
    /// The restore could not run (`500`).
    RestoreFailed,
    /// A kind this client does not know: a newer server sent it. No server sends this value.
    #[default]
    #[serde(other)]
    Unknown,
}

/// The `title` and `status` of a problem, shown flat in [`Problem`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
struct Heading {
    #[serde(default)]
    title: String,
    status: u16,
}

/// The body of an error answer, sent as [`PROBLEM_JSON`].
///
/// `detail` is a fixed text or a text built from validated identifiers; it never holds the text
/// of an error of `tailscale`, `sops`, `docker` or `git`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Problem {
    #[serde(rename = "type", default = "about_blank")]
    category: String,
    #[serde(flatten)]
    heading: Heading,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    kind: ProblemKind,
}

fn about_blank() -> String {
    ABOUT_BLANK.to_owned()
}

impl Problem {
    /// A problem of `kind` answered with `status`, whose phrase is `title`.
    #[must_use]
    pub fn new(status: u16, title: &str, kind: ProblemKind) -> Self {
        Self {
            category: about_blank(),
            heading: Heading {
                title: title.to_owned(),
                status,
            },
            detail: String::new(),
            kind,
        }
    }

    /// The same problem, which says `detail`.
    #[must_use]
    pub fn saying(self, detail: &str) -> Self {
        Self {
            detail: detail.to_owned(),
            ..self
        }
    }

    /// The status the problem was answered with.
    #[must_use]
    pub const fn status(&self) -> u16 {
        self.heading.status
    }

    /// The phrase of the status.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.heading.title
    }

    /// Why the request was refused.
    #[must_use]
    pub const fn kind(&self) -> ProblemKind {
        self.kind
    }

    /// What a person reads about the refusal.
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let heading = &self.heading;
        let said = Some(self.detail.as_str()).filter(|detail| !detail.is_empty());
        match said {
            Some(detail) => write!(formatter, "{} {}: {detail}", heading.status, heading.title),
            None => write!(formatter, "{} {}", heading.status, heading.title),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conflict() -> Problem {
        Problem::new(409, "Conflict", ProblemKind::NotReady).saying("no commit has loaded yet")
    }

    #[test]
    fn a_problem_has_the_wire_shape_of_rfc_9457_with_a_kind() {
        let json = serde_json::to_string(&conflict()).unwrap();
        assert_eq!(
            json,
            r#"{"type":"about:blank","title":"Conflict","status":409,"detail":"no commit has loaded yet","kind":"not_ready"}"#
        );
    }

    #[test]
    fn a_problem_round_trips() {
        let json = serde_json::to_string(&conflict()).unwrap();
        let read: Problem = serde_json::from_str(&json).unwrap();
        assert_eq!(read, conflict());
    }

    #[test]
    fn a_kind_this_client_does_not_know_reads_as_unknown() {
        let json = r#"{"type":"about:blank","title":"Bad Gateway","status":502,"detail":"x","kind":"tag_not_owned"}"#;
        let read: Problem = serde_json::from_str(json).unwrap();
        assert_eq!(read.kind(), ProblemKind::Unknown);
        assert_eq!(read.status(), 502);
    }

    #[test]
    fn a_member_this_client_does_not_know_is_ignored() {
        let json = r#"{"type":"about:blank","title":"Conflict","status":409,"detail":"no commit has loaded yet","kind":"not_ready","instance":"/v1/syncs"}"#;
        let read: Problem = serde_json::from_str(json).unwrap();
        assert_eq!(read, conflict());
    }

    #[test]
    fn a_bare_problem_without_the_optional_members_is_read() {
        let read: Problem = serde_json::from_str(r#"{"status":404}"#).unwrap();
        assert_eq!(read.kind(), ProblemKind::Unknown);
        assert_eq!(read.detail(), "");
        assert_eq!(read.title(), "");
    }

    #[test]
    fn a_problem_reads_as_its_status_and_its_detail() {
        assert_eq!(
            conflict().to_string(),
            "409 Conflict: no commit has loaded yet"
        );
        let bare = Problem::new(403, "Forbidden", ProblemKind::NotAdmitted);
        assert_eq!(bare.to_string(), "403 Forbidden");
    }

    #[test]
    fn the_catch_all_kind_is_the_default() {
        assert_eq!(ProblemKind::default(), ProblemKind::Unknown);
    }
}
