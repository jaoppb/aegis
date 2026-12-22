//! The `aegis` command line: argument parsing and the commands behind it.

pub mod args;
pub mod artefacts;
pub mod exit;
pub mod install;
pub mod markers;
pub mod operate;
pub mod render;
#[cfg(test)]
#[path = "../tests/temp_root/mod.rs"]
pub mod temp_root;

use std::io::Write;
use std::process::ExitCode;

use aegis_adapters::logging::{self, Defaults};
use args::Invocation;
use exit::Output;

/// The release of this binary: the tag of the images `aegis install` installs by default.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What `aegis install` says on standard error: it is the old name of `aegis install`.
const DEPRECATED: &str =
    "aegis: `aegis install` is deprecated, use `aegis install`; it is removed in v0.5.0\n";

fn install(flags: &args::Flags) -> Output {
    match install::image_tag_notice(flags, VERSION) {
        Ok(Some(notice)) => installed(flags).with_notice(&notice),
        Ok(None) => installed(flags),
        Err(failure) => Output::failed(format!("aegis: {failure}\n")),
    }
}

fn installed(flags: &args::Flags) -> Output {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        return Output::failed("aegis: cannot start the async runtime\n");
    };
    match runtime.block_on(install::run(flags)) {
        Ok(done) => Output::said(done.to_string()),
        Err(failure) => Output::failed(format!("aegis: {failure}\n")),
    }
}

fn render(flags: &args::Flags) -> Output {
    let notice = install::image_tag_notice(flags, VERSION);
    let notice = match notice {
        Ok(notice) => notice,
        Err(failure) => return Output::failed(format!("aegis: {failure}\n")),
    };
    let output = rendered(flags);
    match notice {
        Some(text) => output.with_notice(&text),
        None => output,
    }
}

fn rendered(flags: &args::Flags) -> Output {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        return Output::failed("aegis: cannot start the async runtime\n");
    };
    match runtime.block_on(render::run(flags)) {
        Ok(done) => Output::said(done.to_string()),
        Err(failure) => Output::failed(format!("aegis: {failure}\n")),
    }
}

fn artefact<E: std::fmt::Display>(result: Result<String, E>) -> Output {
    match result {
        Ok(text) => Output::said(text),
        Err(failure) => Output::failed(format!("aegis: {failure}\n")),
    }
}

/// The output of an operator command: what it rendered, or why it could not complete.
fn operated(result: Result<aegis_adapters::operator::Rendered, operate::Failure>) -> Output {
    match result {
        Ok(rendered) => Output::ran(&rendered),
        Err(failure) => Output::failed(format!("aegis: {failure}\n")),
    }
}

/// Run the command `arguments` name (the command line without the program name) and say what it
/// printed and how it ended, without printing anything itself.
#[must_use]
pub fn run(arguments: &[String]) -> Output {
    match args::parse(arguments) {
        Ok(Invocation::Install(flags)) => install(&flags),
        Ok(Invocation::Bootstrap(flags)) => install(&flags).with_notice(DEPRECATED),
        Ok(Invocation::Render(flags)) => render(&flags),
        Ok(Invocation::Validate(flags)) => operated(operate::validate(&flags)),
        Ok(Invocation::Status(flags)) => operated(operate::status(&flags)),
        Ok(Invocation::Diff(flags)) => operated(operate::diff(&flags)),
        Ok(Invocation::Sync(flags)) => operated(operate::sync(&flags)),
        Ok(Invocation::Restore(flags)) => operated(operate::restore(&flags)),
        Ok(Invocation::Markers(flags)) => operated(operate::markers(&flags)),
        Ok(Invocation::Updates(flags)) => operated(operate::updates(&flags)),
        Ok(Invocation::Version) => Output::said(format!("aegis {VERSION}\n")),
        Ok(Invocation::Completions(flags)) => artefact(artefacts::completions(&flags)),
        Ok(Invocation::Man(flags)) => artefact(artefacts::man_pages(&flags)),
        Ok(Invocation::Help(usage)) => Output::said(usage),
        Err(failure) => Output::failed(format!("aegis: {failure}\n")),
    }
}

/// Print what a command produced, and give the exit code of the process. A command that cannot
/// write its output could not complete.
fn emit(output: &Output) -> ExitCode {
    let out = write!(std::io::stdout(), "{}", output.out());
    let err = write!(std::io::stderr(), "{}", output.err());
    if out.is_err() || err.is_err() {
        return ExitCode::from(exit::Exit::Failed.code());
    }
    output.code()
}

/// Run the command `arguments` name (the command line without the program name) and give the exit
/// code of the process: `0` clean, `1` a check found something, `2` the command could not
/// complete.
#[must_use = "the exit code is what the process returns"]
pub fn execute(arguments: &[String]) -> ExitCode {
    match logging::install(Defaults::Cli) {
        Ok(()) => emit(&run(arguments)),
        Err(failure) => emit(&Output::failed(format!("aegis: {failure}\n"))),
    }
}
