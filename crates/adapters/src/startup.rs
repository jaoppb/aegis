//! How a service binary reports why it stopped.

use std::fmt::Display;
use std::io::Write;
use std::process::ExitCode;

/// The exit code of a service that ended with `outcome`, after reporting a failure.
///
/// The failure is written to stderr as `Error: ` and its `Display` text, which names the cause;
/// `Debug` would name only the variants. It does not go through `tracing`, so it shows even when
/// logging could not be installed.
pub fn exit_code_of<Failure: Display>(outcome: Result<(), Failure>) -> ExitCode {
    let Err(failure) = outcome else {
        return ExitCode::SUCCESS;
    };
    drop(writeln!(std::io::stderr(), "Error: {failure}"));
    ExitCode::FAILURE
}
