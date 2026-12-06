//! The git adapter's deadline, driven by a fake process and clock instead of a real git.

use std::future::Future;
use std::time::Duration;

use aegis_adapters::GitCheckout;
use aegis_application::{
    Checkout, Clock, Elapsed, Executor, Process, ProcessOutput, ProcessRequest, Reason,
};
use aegis_domain::CommitSha;

/// A clock whose limit has always already passed, unless the work is ready at once.
#[cfg(test)]
struct Expired;

#[cfg(test)]
impl Clock for Expired {
    async fn timeout<Work>(&self, _limit: Duration, work: Work) -> Result<Work::Output, Elapsed>
    where
        Work: Future + Send,
        Work::Output: Send,
    {
        let mut work = Box::pin(work);
        std::future::poll_fn(|context| match work.as_mut().poll(context) {
            std::task::Poll::Ready(done) => std::task::Poll::Ready(Ok(done)),
            std::task::Poll::Pending => std::task::Poll::Ready(Err(Elapsed)),
        })
        .await
    }
}

/// A git that never answers.
#[cfg(test)]
struct Hangs;

#[cfg(test)]
impl Process for Hangs {
    async fn run(&self, _request: &ProcessRequest) -> Result<ProcessOutput, Reason> {
        std::future::pending().await
    }
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[test]
fn a_git_that_never_answers_is_a_timed_out_error_without_a_real_sleep() {
    let runner = Executor::new(Hangs, Expired);
    let git = GitCheckout::with_runner("git", "/secret/path", runner);
    let commit = CommitSha::new("abcdef0").unwrap();
    let error = block_on(git.sync(&commit)).unwrap_err();
    let text = error.to_string();
    assert!(text.contains("timed out"));
    assert!(!text.contains("secret"));
}
