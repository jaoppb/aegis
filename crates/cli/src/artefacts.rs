//! The files packagers install next to the binary: shell completions and man pages.
//!
//! Both are generated from [`crate::args::command`], the definition `aegis` parses its own command
//! line with, so they cannot drift from it and nothing of them is checked in.

use std::path::Path;

use clap_complete::Shell;

use crate::args::{Flags, UsageError, command};

/// The name the completions and the pages are written for.
const PROGRAM: &str = "aegis";

/// Why the artefacts could not be written.
#[derive(Debug, thiserror::Error)]
pub enum ArtefactError {
    /// The command line was not understood.
    #[error(transparent)]
    Usage(#[from] UsageError),
    /// The pages could not be written into the directory.
    #[error("cannot write the man pages into {directory}: {cause}")]
    Write {
        /// The directory that was asked for.
        directory: String,
        /// Why the write failed.
        cause: std::io::Error,
    },
}

fn shell_of(name: &str) -> Option<Shell> {
    match name {
        "bash" => Some(Shell::Bash),
        "zsh" => Some(Shell::Zsh),
        "fish" => Some(Shell::Fish),
        _ => None,
    }
}

/// The completions of the shell `flags` names, as the script the shell loads.
///
/// # Errors
///
/// Returns [`UsageError::Required`] when no known shell was named.
pub fn completions(flags: &Flags) -> Result<String, UsageError> {
    let named = flags.path().and_then(shell_of);
    let shell = named.ok_or(UsageError::Required("shell"))?;
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut command(), PROGRAM, &mut script);
    Ok(String::from_utf8_lossy(&script).into_owned())
}

/// Write one man page per command, `aegis.1` and `aegis-<command>.1`, into the directory of
/// `--dir`, and say which directory.
///
/// # Errors
///
/// Returns [`ArtefactError::Usage`] without `--dir`, and [`ArtefactError::Write`] when the pages
/// cannot be written.
pub fn man_pages(flags: &Flags) -> Result<String, ArtefactError> {
    let directory = flags.required("--dir")?;
    std::fs::create_dir_all(directory).map_err(|cause| write_failure(directory, cause))?;
    clap_mangen::generate_to(command(), Path::new(directory))
        .map_err(|cause| write_failure(directory, cause))?;
    Ok(format!("wrote the man pages into {directory}\n"))
}

fn write_failure(directory: &str, cause: std::io::Error) -> ArtefactError {
    ArtefactError::Write {
        directory: directory.to_owned(),
        cause,
    }
}
