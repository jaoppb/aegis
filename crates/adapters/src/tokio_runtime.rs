//! The one implementation of the [`Process`] and [`Clock`] ports, on `tokio`.

use std::future::Future;
use std::process::Stdio;
use std::time::Duration;

use aegis_application::process::{Inheritance, Printed};
use aegis_application::{
    Clock, Elapsed, Executor, Exit, Process, ProcessOutput, ProcessRequest, Reason,
};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdin, Command};
use tracing::Instrument;

/// Runs a program with a [`Process`] on `tokio` and a [`Clock`] on its timer.
pub type TokioRunner = Executor<TokioProcess, TokioClock>;

/// The time of the `tokio` runtime.
#[derive(Debug, Clone, Copy, Default)]
pub struct TokioClock;

impl Clock for TokioClock {
    async fn timeout<Work>(&self, limit: Duration, work: Work) -> Result<Work::Output, Elapsed>
    where
        Work: Future + Send,
        Work::Output: Send,
    {
        tokio::time::timeout(limit, work).await.map_err(|_| Elapsed)
    }
}

/// Runs programs with `tokio::process`, killing the child when the run is dropped.
///
/// No argument, variable or output is ever kept in an error: only the failure kind is.
#[derive(Debug, Clone, Copy, Default)]
pub struct TokioProcess;

impl Process for TokioProcess {
    async fn run(&self, request: &ProcessRequest) -> Result<ProcessOutput, Reason> {
        let span = tracing::debug_span!(
            "process",
            program = request.program().as_str(),
            exit = tracing::field::Empty,
        );
        let result = execute(request).instrument(span.clone()).await;
        record_exit(&span, &result);
        result
    }
}

/// Put how the program ended on its span, when it ran.
fn record_exit(span: &tracing::Span, result: &Result<ProcessOutput, Reason>) {
    if let Ok(output) = result {
        span.record("exit", tracing::field::display(output.exit()));
    }
}

/// Spawn the program and wait for it. The span around it holds the program name only: never the
/// arguments, the environment, the input or the output.
async fn execute(request: &ProcessRequest) -> Result<ProcessOutput, Reason> {
    let child = command_of(request)
        .spawn()
        .map_err(|failure| kind(&failure))?;
    let output = feed_and_wait(child, request.stdin().as_bytes().to_vec()).await?;
    Ok(ProcessOutput::new(
        exit_of(output.status),
        Printed::new(output.stdout),
        Printed::new(output.stderr),
    ))
}

fn command_of(request: &ProcessRequest) -> Command {
    let mut command = Command::new(request.program().as_str());
    command.args(
        request
            .argument_list()
            .as_slice()
            .iter()
            .map(aegis_application::process::Argument::as_str),
    );
    apply_surroundings(&mut command, request);
    command.kill_on_drop(true);
    command.stdin(if request.stdin().is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command
}

fn apply_surroundings(command: &mut Command, request: &ProcessRequest) {
    let surroundings = request.surroundings();
    if let Inheritance::Only(names) = surroundings.inheritance() {
        command.env_clear();
        let set = names
            .as_slice()
            .iter()
            .filter_map(|name| std::env::var_os(name.as_str()).map(|value| (name.as_str(), value)));
        command.envs(set);
    }
    for variable in surroundings.variables().as_slice() {
        command.env(variable.name().as_str(), variable.value().as_str());
    }
    if let Some(directory) = surroundings.directory() {
        command.current_dir(directory.as_path());
    }
}

fn exit_of(status: std::process::ExitStatus) -> Exit {
    status.code().map_or_else(Exit::signalled, Exit::code)
}

/// Feed `input` and wait for the child. A child that exits without reading all of its input is
/// not an error: the exit status says how the run went.
async fn feed_and_wait(mut child: Child, input: Vec<u8>) -> Result<std::process::Output, Reason> {
    if let Some(stdin) = child.stdin.take() {
        feed(stdin, &input).await?;
    }
    child
        .wait_with_output()
        .await
        .map_err(|failure| kind(&failure))
}

async fn feed(mut stdin: ChildStdin, input: &[u8]) -> Result<(), Reason> {
    match stdin.write_all(input).await {
        Err(failure) if failure.kind() != std::io::ErrorKind::BrokenPipe => Err(kind(&failure)),
        _ => Ok(()),
    }
}

fn kind(failure: &std::io::Error) -> Reason {
    Reason::new(&failure.kind())
}
