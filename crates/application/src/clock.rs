//! The port for time: a deadline on any piece of work, so no adapter reaches for a runtime timer.

use std::future::Future;
use std::time::Duration;

/// The work did not finish within its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed;

/// What the application knows about time.
pub trait Clock {
    /// Run `work` for at most `limit`. Dropping the work when the limit passes cancels it.
    ///
    /// # Errors
    ///
    /// Returns [`Elapsed`] when `work` had not finished within `limit`.
    fn timeout<Work>(
        &self,
        limit: Duration,
        work: Work,
    ) -> impl Future<Output = Result<Work::Output, Elapsed>> + Send
    where
        Work: Future + Send,
        Work::Output: Send;
}
