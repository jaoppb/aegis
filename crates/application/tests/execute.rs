//! The executor over fake process and clock ports: deadlines need no real child and no sleep.

use std::future::Future;
use std::time::Duration;

use aegis_application::process::Printed;
use aegis_application::{
    Clock, Elapsed, Execute, Executor, Exit, Process, ProcessOutput, ProcessRequest, Program,
    Reason, Surroundings,
};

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

/// A process that never finishes.
#[cfg(test)]
struct Hangs;

#[cfg(test)]
impl Process for Hangs {
    async fn run(&self, _request: &ProcessRequest) -> Result<ProcessOutput, Reason> {
        std::future::pending().await
    }
}

/// A process that finishes with a canned output.
#[cfg(test)]
struct Succeeds;

#[cfg(test)]
impl Process for Succeeds {
    fn run(
        &self,
        _request: &ProcessRequest,
    ) -> impl Future<Output = Result<ProcessOutput, Reason>> + Send {
        std::future::ready(Ok(ProcessOutput::new(
            Exit::code(0),
            Printed::new(b"done".to_vec()),
            Printed::default(),
        )))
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

#[cfg(test)]
fn request() -> ProcessRequest {
    let request = ProcessRequest::new(Program::new("tool"), Surroundings::only(&["PATH"]));
    request.argument("--flag").input("secret")
}

#[test]
fn work_that_outlives_its_limit_is_a_timeout_without_a_real_sleep() {
    let executor = Executor::new(Hangs, Expired);
    let error = block_on(executor.execute(&request(), Duration::from_hours(1))).unwrap_err();
    assert_eq!(error.to_string(), "timed out");
}

#[test]
fn a_finished_program_hands_its_output_back() {
    let process = Succeeds;
    let executor = Executor::new(process, Expired);
    let output = block_on(executor.execute(&request(), Duration::from_secs(1))).unwrap();
    assert_eq!(output.stdout(), b"done");
    assert!(output.exit().succeeded());
}

#[test]
fn a_request_never_prints_its_input() {
    assert!(!format!("{:?}", request()).contains("secret"));
}
