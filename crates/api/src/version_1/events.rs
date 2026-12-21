//! The answer of `GET /v1/events`: a page of the event history, newest first.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::status::EventStatus;

/// The path of the event history, served by the controller to an operator.
///
/// `GET` answers with an [`EventPage`], newest first. The query takes [`LIMIT_QUERY`], [`CURSOR_QUERY`], [`HOST_QUERY`]
/// and [`RESULT_QUERY`], all optional; a parameter that is not valid is a `400`
/// (`malformed_request`).
pub const EVENTS_PATH: &str = "/v1/events";

/// The query parameter of `GET /v1/events` that sets how many events a page holds: `1` to `200`,
/// `50` when it is absent.
pub const LIMIT_QUERY: &str = "limit";

/// The query parameter of `GET /v1/events` that continues from the `next_cursor` of a page.
pub const CURSOR_QUERY: &str = "cursor";

/// The query parameter of `GET /v1/events` that keeps the events of one host.
pub const HOST_QUERY: &str = "host";

/// The query parameter of `GET /v1/events` that keeps the events of one result (`running`,
/// `failed`, `invalid`, `orphaned`, `purged` or `unanswered`).
pub const RESULT_QUERY: &str = "result";

/// One page of the event history, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EventPage {
    events: Vec<EventStatus>,
    next_cursor: Option<String>,
}

impl EventPage {
    /// A page of `events` that is the last when `next_cursor` is `None`.
    #[must_use]
    pub const fn new(events: Vec<EventStatus>, next_cursor: Option<String>) -> Self {
        Self {
            events,
            next_cursor,
        }
    }

    /// The events of the page, newest first.
    #[must_use]
    pub fn events(&self) -> &[EventStatus] {
        &self.events
    }

    /// The cursor of the next page, `None` for the last page.
    #[must_use]
    pub fn next_cursor(&self) -> Option<&str> {
        self.next_cursor.as_deref()
    }
}
