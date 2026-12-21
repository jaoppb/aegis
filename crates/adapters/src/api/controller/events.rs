//! `GET /v1/events`: the event history a page at a time, newest first, for an operator.

use std::sync::Arc;

use aegis_api::version_1::{
    CURSOR_QUERY, EVENTS_PATH, EventPage, EventResult, HOST_QUERY, LIMIT_QUERY, RESULT_QUERY,
};
use aegis_application::{Count, Ending, Leaf, Place, Sieve};
use aegis_domain::HostName;
use axum::extract::{RawQuery, State};
use axum::routing::get;
use axum::{Json, Router};

use super::{Shared, history};
use crate::api::documented::{Malformed, OperatorCalls};
use crate::api::refusal::{Refusal, malformed};

/// How many events a page holds when the caller does not say.
const DEFAULT_PAGE: usize = 50;

/// The most events a page holds.
const MOST_PER_PAGE: usize = 200;

/// The routes of the event history, to be served behind the operator check.
pub(super) fn routes(shared: Arc<Shared>) -> Router {
    Router::new()
        .route(EVENTS_PATH, get(list))
        .with_state(shared)
}

/// What the query of a request asks for, built one parameter at a time.
struct Asking {
    limit: Count,
    cursor: Option<Place>,
    sieve: Sieve,
}

impl Asking {
    const fn nothing() -> Self {
        Self {
            limit: Count::new(DEFAULT_PAGE),
            cursor: None,
            sieve: Sieve::new(),
        }
    }

    /// The asking with the parameter `name` set to `value`.
    fn with(self, name: &str, value: &str) -> Result<Self, Refusal> {
        match name {
            LIMIT_QUERY => Ok(Self {
                limit: limit_of(value)?,
                ..self
            }),
            CURSOR_QUERY => Ok(Self {
                cursor: Some(place_of(value)?),
                ..self
            }),
            HOST_QUERY => Ok(Self {
                sieve: self.sieve.of_host(host_of(value)?),
                ..self
            }),
            RESULT_QUERY => Ok(Self {
                sieve: self.sieve.ended(ending_of(value)?),
                ..self
            }),
            _ => Err(malformed(
                &"the query has a parameter the route does not take",
            )),
        }
    }

    fn leaf(self) -> Leaf {
        let first = Leaf::first(self.sieve, self.limit);
        match self.cursor {
            Some(place) => first.before(place),
            None => first,
        }
    }
}

fn limit_of(value: &str) -> Result<Count, Refusal> {
    let number = value.parse::<usize>().ok();
    let fits = number.filter(|count| (1..=MOST_PER_PAGE).contains(count));
    let detail = "the limit is a whole number from 1 to 200";
    fits.map(Count::new).ok_or_else(|| malformed(&detail))
}

fn place_of(value: &str) -> Result<Place, Refusal> {
    let known = history::place_of(value);
    known.ok_or_else(|| malformed(&"the cursor is not one this route gave"))
}

fn host_of(value: &str) -> Result<HostName, Refusal> {
    HostName::new(value).map_err(|error| malformed(&error))
}

fn ending_of(value: &str) -> Result<Ending, Refusal> {
    let known = Ending::from_word(value);
    known.ok_or_else(|| malformed(&"the result is not one an event can have"))
}

/// The page a query asks for.
fn leaf_of(query: Option<&str>) -> Result<Leaf, Refusal> {
    let mut pairs = query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty());
    let asking = pairs.try_fold(Asking::nothing(), |asking, pair| {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        asking.with(name, value)
    })?;
    Ok(asking.leaf())
}

/// A page of the event history, newest first.
#[utoipa::path(
    get,
    path = EVENTS_PATH,
    operation_id = "list_events",
    tag = "operator",
    params(
        ("limit" = Option<usize>, Query, description = "How many events the page holds, 1 to 200; 50 when absent."),
        ("cursor" = Option<String>, Query, description = "The `next_cursor` of the page before."),
        ("host" = Option<String>, Query, description = "Keep the events of this host."),
        ("result" = Option<EventResult>, Query, description = "Keep the events with this result."),
    ),
    responses(
        (status = 200, description = "A page of events, newest first, and the cursor of the next page when there is one.", body = EventPage),
        OperatorCalls, Malformed,
    ),
)]
pub(super) async fn list(
    State(shared): State<Arc<Shared>>,
    RawQuery(query): RawQuery,
) -> Result<Json<EventPage>, Refusal> {
    let leaf = leaf_of(query.as_deref())?;
    let Some(chronicle) = shared.chronicle().await else {
        return Ok(Json(EventPage::new(Vec::new(), None)));
    };
    Ok(Json(history::paged(chronicle, &leaf).await))
}
