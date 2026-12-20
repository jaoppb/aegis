//! The extractors of the handlers: axum's own, with a problem body for what they reject.
//!
//! axum answers a body, a path or a missing extension it cannot use with plain text. These wrap
//! its extractors so the rejection is a [`Refusal`] like every other error of the API.

use aegis_api::version_1::ProblemKind;
use aegis_application::Caller;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, Path, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use serde::de::DeserializeOwned;

use super::refusal::{Refusal, internal, malformed};

/// Why a body was rejected, by the status axum gave its rejection.
fn rejected(status: StatusCode) -> Refusal {
    if status == StatusCode::PAYLOAD_TOO_LARGE {
        let detail = "the body is larger than the route takes";
        return Refusal::new(status, ProblemKind::TooLarge, &detail);
    }
    let detail = "the body is not what the route takes";
    Refusal::new(status, ProblemKind::MalformedRequest, &detail)
}

/// The JSON body of a request.
pub(super) struct Sent<Value>(Value);

impl<Value> Sent<Value> {
    /// The body.
    pub(super) fn into_inner(self) -> Value {
        self.0
    }
}

impl<Context, Value> FromRequest<Context> for Sent<Value>
where
    Context: Send + Sync,
    Value: DeserializeOwned,
{
    type Rejection = Refusal;

    async fn from_request(request: Request, context: &Context) -> Result<Self, Refusal> {
        let read = Json::<Value>::from_request(request, context).await;
        let Json(value) = read.map_err(|rejection| rejected(rejection.status()))?;
        Ok(Self(value))
    }
}

/// The whole body of a request, as bytes.
pub(super) struct Whole(Bytes);

impl Whole {
    /// The bytes.
    pub(super) fn into_inner(self) -> Bytes {
        self.0
    }
}

impl<Context: Send + Sync> FromRequest<Context> for Whole {
    type Rejection = Refusal;

    async fn from_request(request: Request, context: &Context) -> Result<Self, Refusal> {
        let read = Bytes::from_request(request, context).await;
        let bytes = read.map_err(|rejection| rejected(rejection.status()))?;
        Ok(Self(bytes))
    }
}

/// The parameters of the path of a request.
pub(super) struct Named<Value>(Value);

impl<Value> Named<Value> {
    /// The parameters.
    pub(super) fn into_inner(self) -> Value {
        self.0
    }
}

impl<Context, Value> FromRequestParts<Context> for Named<Value>
where
    Context: Send + Sync,
    Value: DeserializeOwned + Send,
{
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, context: &Context) -> Result<Self, Refusal> {
        let read = Path::<Value>::from_request_parts(parts, context).await;
        let Path(value) = read.map_err(|_| malformed(&"the path is not what the route takes"))?;
        Ok(Self(value))
    }
}

/// Who the request comes from, as the guard resolved it.
pub(super) struct Calling(Caller);

impl Calling {
    /// The caller.
    pub(super) fn into_inner(self) -> Caller {
        self.0
    }
}

impl<Context: Send + Sync> FromRequestParts<Context> for Calling {
    type Rejection = Refusal;

    fn from_request_parts(
        parts: &mut Parts,
        _context: &Context,
    ) -> impl Future<Output = Result<Self, Refusal>> + Send {
        let caller = parts.extensions.get::<Caller>().cloned();
        let known = caller.ok_or_else(|| internal("the route is served without its guard"));
        std::future::ready(known.map(Self))
    }
}
