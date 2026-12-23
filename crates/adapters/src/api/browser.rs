//! The checks of an operator's request that keep a web page from acting as the operator.
//!
//! A browser on an operator's device is an operator by `WhoIs` alone. Two checks, in this order:
//! the `Host` must be a name of the controller (a page reaching it under another name through DNS
//! rebinding fails), and an unsafe method, or the stream of the fleet, must not carry a foreign
//! `Origin` (a cross-site request fails). A tagged agent is never checked, and the CLI sends no `Origin`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use aegis_api::version_1::FLEET_CHANGES_PATH;
use aegis_application::{OwnNameSource, OwnNames, OwnNamesError, Reason};
use axum::extract::Request;
use axum::http::Method;
use axum::http::header::{HOST, ORIGIN};

use super::refusal::{Refusal, foreign_origin, misdirected, own_name_unavailable};

type Reading = Pin<Box<dyn Future<Output = Result<OwnNames, OwnNamesError>> + Send>>;

/// Something that reads the names, behind a trait object so a server holds no type parameter.
trait Reader: Send + Sync {
    fn reading(&self) -> Reading;
}

async fn read_from<Source: OwnNameSource + Send + Sync>(
    source: Arc<Source>,
) -> Result<OwnNames, OwnNamesError> {
    source.read().await
}

struct Reads<Source>(Arc<Source>);

impl<Source> Reader for Reads<Source>
where
    Source: OwnNameSource + Send + Sync + 'static,
{
    fn reading(&self) -> Reading {
        Box::pin(read_from(Arc::clone(&self.0)))
    }
}

/// Reads nothing: every reading fails.
struct Absent;

impl Reader for Absent {
    fn reading(&self) -> Reading {
        let reason = Reason::new(&"no source of names");
        Box::pin(std::future::ready(Err(OwnNamesError::Unavailable(reason))))
    }
}

/// Where a server reads the names it answers to, whatever the source.
#[derive(Clone)]
pub(super) struct Names(Arc<dyn Reader>);

impl Names {
    /// The names `source` reads.
    pub(super) fn reading<Source>(source: Source) -> Self
    where
        Source: OwnNameSource + Send + Sync + 'static,
    {
        Self(Arc::new(Reads(Arc::new(source))))
    }

    /// No names: every reading fails. It is what a server that admits no operator holds, which
    /// never asks.
    pub(super) fn none() -> Self {
        Self(Arc::new(Absent))
    }

    /// The names now. A failure is logged by kind only and answers `503`.
    pub(super) async fn read(&self) -> Result<OwnNames, Refusal> {
        let read = self.0.reading().await;
        read.map_err(|_| unavailable())
    }
}

/// The refusal of a request when the names could not be read, logged by kind only.
fn unavailable() -> Refusal {
    tracing::warn!(kind = "own_name_unavailable", "cannot check the Host");
    own_name_unavailable()
}

impl std::fmt::Debug for Names {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Names")
    }
}

/// Whether the method changes state, so a foreign `Origin` is refused on it.
fn is_unsafe(method: &Method) -> bool {
    [Method::POST, Method::PUT, Method::DELETE].contains(method)
}

/// Whether a foreign `Origin` is refused on the request: it changes state, or it opens the stream
/// of the fleet, which a page of another origin must not hold open.
fn guards_origin(request: &Request) -> bool {
    is_unsafe(request.method()) || request.uri().path() == FLEET_CHANGES_PATH
}

/// The `Host` header as the client sent it.
fn host_of(request: &Request) -> Option<&str> {
    request.headers().get(HOST)?.to_str().ok()
}

/// Whether `origin` is `http://` or `https://` followed by `host`, in any case.
fn is_origin_of(origin: &str, host: &str) -> bool {
    let lowered = origin.to_ascii_lowercase();
    let own = host.to_ascii_lowercase();
    let named = |scheme: &str| lowered.strip_prefix(scheme) == Some(own.as_str());
    named("http://") || named("https://")
}

/// Refuse a guarded request (see [`guards_origin`]) whose `Origin` is not the controller under the `Host` it validated.
/// No `Origin` passes, and `Origin: null` is foreign.
fn check_origin(request: &Request, host: &str) -> Result<(), Refusal> {
    if !guards_origin(request) {
        return Ok(());
    }
    let Some(origin) = request.headers().get(ORIGIN) else {
        return Ok(());
    };
    let same = origin.to_str().is_ok_and(|text| is_origin_of(text, host));
    same.then_some(()).ok_or_else(foreign_origin)
}

/// Check the `Host`, then the `Origin`, of an operator's request.
pub(super) fn check(own: &OwnNames, request: &Request) -> Result<(), Refusal> {
    let host = host_of(request).filter(|each| own.accepts(each));
    let host = host.ok_or_else(misdirected)?;
    check_origin(request, host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;

    fn request(method: Method, host: Option<&str>, origin: Option<&str>) -> Request {
        let builder = Request::builder().method(method).uri("/v1/fleet");
        let builder = host
            .into_iter()
            .fold(builder, |each, value| each.header(HOST, value));
        let builder = origin
            .into_iter()
            .fold(builder, |each, value| each.header(ORIGIN, value));
        builder.body(Body::empty()).unwrap()
    }

    #[test]
    fn an_origin_is_the_host_under_either_scheme_in_any_case() {
        assert!(is_origin_of("http://ctl:7480", "ctl:7480"));
        assert!(is_origin_of("HTTPS://CTL:7480", "ctl:7480"));
        assert!(!is_origin_of("http://evil.example", "ctl:7480"));
        assert!(!is_origin_of("null", "ctl:7480"));
        assert!(!is_origin_of("ftp://ctl:7480", "ctl:7480"));
    }

    #[test]
    fn a_safe_method_ignores_the_origin() {
        let get = request(Method::GET, Some("ctl"), Some("http://evil.example"));
        assert!(check_origin(&get, "ctl").is_ok());
    }

    #[test]
    fn an_unsafe_method_without_an_origin_passes() {
        let post = request(Method::POST, Some("ctl"), None);
        assert!(check_origin(&post, "ctl").is_ok());
    }

    #[test]
    fn an_unsafe_method_with_a_foreign_or_null_origin_is_refused() {
        let foreign = request(Method::PUT, Some("ctl"), Some("http://evil.example"));
        let null = request(Method::DELETE, Some("ctl"), Some("null"));
        assert!(check_origin(&foreign, "ctl").is_err());
        assert!(check_origin(&null, "ctl").is_err());
    }
}
