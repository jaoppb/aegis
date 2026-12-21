//! The answers a route documents in the `OpenAPI` document besides its own success.
//!
//! Every error of the API is a problem ([`Problem`], `application/problem+json`), so each answer
//! here is a status with the problem body. A route lists them in its `#[utoipa::path]`
//! `responses(...)` next to its own statuses: one of the caller sets (`OperatorCalls`,
//! `AgentCalls`, `AnyCalls`) for what the caller check answers, and the status sets
//! (`Malformed`, `NotFound`, ...) it can refuse with. A new route is one annotation of these.

use std::collections::BTreeMap;

use aegis_api::version_1::PROBLEM_JSON;
use utoipa::IntoResponses;
use utoipa::openapi::RefOr;
use utoipa::openapi::content::ContentBuilder;
use utoipa::openapi::response::{Response, ResponseBuilder};
use utoipa::openapi::schema::Ref;

/// The response of `description` that carries a problem body.
fn problem(description: &str) -> RefOr<Response> {
    let schema = Ref::from_schema_name("Problem");
    let content = ContentBuilder::new().schema(Some(schema)).build();
    let response = ResponseBuilder::new()
        .description(description)
        .content(PROBLEM_JSON, content)
        .build();
    RefOr::T(response)
}

/// Declares a unit type that documents `answers` as problem responses.
macro_rules! problems {
    ($(#[$meta:meta])* $name:ident: $(($status:literal, $text:literal)),+ $(,)?) => {
        $(#[$meta])*
        pub(super) struct $name;

        impl IntoResponses for $name {
            fn responses() -> BTreeMap<String, RefOr<Response>> {
                let mut answers = BTreeMap::new();
                $(answers.insert($status.to_owned(), problem($text));)+
                answers
            }
        }
    };
}

problems! {
    /// What the check of the operator routes answers.
    OperatorCalls:
        ("403", "The caller is not an operator (`not_admitted`), or an unsafe request carries an `Origin` that is not the controller (`foreign_origin`)."),
        ("421", "The `Host` is not a name or address of the controller (`misdirected`)."),
        ("503", "The whois lookup failed, so the caller is unknown (`identity_unavailable`), or the controller could not read its own names to check the `Host` (`own_name_unavailable`)."),
}

problems! {
    /// What the check of the routes of the tagged peer answers.
    AgentCalls:
        ("403", "The caller is not tagged as an agent (`not_admitted`), or is the agent of another host (`wrong_host`)."),
        ("503", "The whois lookup failed, so the caller is unknown (`identity_unavailable`)."),
}

problems! {
    /// What the check of the routes of an agent or an operator answers.
    AnyCalls:
        ("403", "The caller is neither an agent nor an operator (`not_admitted`), or an operator's unsafe request carries an `Origin` that is not the controller (`foreign_origin`)."),
        ("421", "An operator's `Host` is not a name or address of the controller (`misdirected`)."),
        ("503", "The whois lookup failed, so the caller is unknown (`identity_unavailable`), or the controller could not read its own names to check an operator's `Host` (`own_name_unavailable`)."),
}

problems! {
    /// A body, a path, a name or a header the route does not take.
    Malformed:
        ("400", "The request is not what the route takes (`malformed_request`)."),
}

problems! {
    /// A body over the route's limit.
    TooLarge:
        ("413", "The body is larger than the route takes (`too_large`)."),
}

problems! {
    /// Something the request names does not exist.
    NotFound:
        ("404", "The host, volume, archive or marker the path names does not exist (`no_such_host`, `no_such_volume`, `no_such_archive`, `no_such_marker`)."),
}

problems! {
    /// The state of the controller or of an agent does not allow the request now.
    Conflict:
        ("409", "The request conflicts with the state of the controller or the agent (`not_ready`, `commit_unreadable`, `ambiguous_node`, `busy`, `safety_kept`)."),
}

problems! {
    /// A call the controller made for the request failed.
    BadGateway:
        ("502", "The repository, Tailscale or an agent could not be reached (`repository_unreachable`, `tailnet_tag_denied`, `tailnet_scope_missing`, `tailnet_credentials_rejected`, `tailnet_rate_limited`, `tailnet_unavailable`, `tailnet_failed`, `agent_failed`)."),
}

problems! {
    /// A caller that asked too often.
    RateLimited:
        ("429", "Too many sidecar keys were minted in the window (`rate_limited`)."),
}

problems! {
    /// A webhook whose signature is not valid.
    Unsigned:
        ("401", "The signature of the body is missing or wrong (`signature_invalid`)."),
}
