//! The tokio process and clock against children that do not read their stdin.

use std::time::Duration;

use aegis_adapters::TokioRunner;
use aegis_application::{Execute, ProcessOutput, ProcessRequest, Program, Reason, Surroundings};

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn shell(script: &str, input: &str) -> ProcessRequest {
    let request = ProcessRequest::new(Program::new("sh"), Surroundings::everything());
    request.arguments(["-c", script]).input(input)
}

#[cfg(test)]
async fn run(request: ProcessRequest, limit: Duration) -> Result<ProcessOutput, Reason> {
    TokioRunner::default().execute(&request, limit).await
}

#[cfg(test)]
mod children {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    #[test]
    fn a_child_that_exits_without_reading_a_large_input_is_judged_by_its_status() {
        let input = "x".repeat(4 * 1024 * 1024);
        let output = block_on(run(shell("exit 0", &input), LIMIT)).unwrap();
        assert!(output.exit().succeeded());
    }

    #[test]
    fn a_failing_child_that_ignores_its_input_reports_its_own_status() {
        let input = "x".repeat(4 * 1024 * 1024);
        let output = block_on(run(shell("exit 3", &input), LIMIT)).unwrap();
        assert_eq!(output.exit().exit_code(), Some(3));
    }

    #[test]
    fn an_empty_input_gives_the_child_no_stdin_to_wait_on() {
        let output = block_on(run(shell("cat; echo done", ""), LIMIT)).unwrap();
        assert_eq!(String::from_utf8_lossy(output.stdout()), "done\n");
    }

    #[test]
    fn a_child_that_reads_its_input_gets_all_of_it() {
        let output = block_on(run(shell("cat", "hello"), LIMIT)).unwrap();
        assert_eq!(String::from_utf8_lossy(output.stdout()), "hello");
    }

    #[test]
    fn a_child_that_outlives_its_limit_times_out() {
        let request = shell("sleep 30", "");
        let error = block_on(run(request, Duration::from_millis(100))).unwrap_err();
        assert_eq!(error.to_string(), "timed out");
    }
}
