//! Runs a program under a deadline, from the [`Process`] and [`Clock`] ports.

use std::future::Future;
use std::time::Duration;

use crate::clock::Clock;
use crate::process::{Process, ProcessOutput, ProcessRequest};
use crate::source::Reason;

/// Runs a program and gives up on it after a limit.
pub trait Execute: Sync {
    /// Run `request` for at most `limit`; the child is ended when the limit passes.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] saying `timed out` when the limit passed, otherwise the reason the
    /// program could not be run.
    fn execute(
        &self,
        request: &ProcessRequest,
        limit: Duration,
    ) -> impl Future<Output = Result<ProcessOutput, Reason>> + Send;
}

/// The [`Execute`] built from a [`Process`] and a [`Clock`].
#[derive(Debug, Clone, Default)]
pub struct Executor<Running, Timing> {
    process: Running,
    clock: Timing,
}

impl<Running, Timing> Executor<Running, Timing> {
    /// Run programs with `process`, timing them with `clock`.
    #[must_use]
    pub const fn new(process: Running, clock: Timing) -> Self {
        Self { process, clock }
    }
}

impl<Running, Timing> Execute for Executor<Running, Timing>
where
    Running: Process + Sync,
    Timing: Clock + Sync,
{
    async fn execute(
        &self,
        request: &ProcessRequest,
        limit: Duration,
    ) -> Result<ProcessOutput, Reason> {
        let finished = self.clock.timeout(limit, self.process.run(request)).await;
        finished.map_err(|_| Reason::new(&"timed out"))?
    }
}
