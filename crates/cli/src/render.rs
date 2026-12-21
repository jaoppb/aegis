//! `aegis render`: turn the install record and the flags into a plan and write the stack files of
//! this host again.

use std::path::PathBuf;

use aegis_adapters::install::{FileRecords, LocalHost};
use aegis_adapters::logging::{Tracing, rendering};
use aegis_application::{
    AgentEndpoint, ControllerChoice, InstallPlan, InstallRecord, InstallRecords, RecordError,
    Render, RenderError, RenderReport, no_credentials,
};
use aegis_domain::Login;

use crate::args::{Flags, UsageError};
use crate::install::{DEFAULT_STACKS, layout, path_of, planned};

/// Something went wrong while rendering.
#[derive(Debug, thiserror::Error)]
pub enum RenderFailure {
    /// A flag is missing or invalid.
    #[error("{0}")]
    Usage(#[from] UsageError),
    /// The install record cannot be read.
    #[error("{0}")]
    Record(#[from] RecordError),
    /// A step of the render failed.
    #[error("{0}")]
    Step(#[from] RenderError),
}

/// The flags that say what `record` says, so the flags of the command line can be laid over it.
#[must_use]
pub fn record_flags(record: &InstallRecord) -> Flags {
    let plan = record.plan();
    let sources = plan.sources();
    let flags = Flags::default()
        .with("--host", plan.host().as_str())
        .with("--repo", sources.repo().as_str())
        .with("--controller", sources.controller().as_str())
        .with("--checkout", sources.checkout().as_str())
        .with("--state", sources.state().as_str());
    let flags = match sources.ssh_key_dir() {
        Some(directory) => flags.with("--ssh-key-dir", directory.as_str()),
        None => flags,
    };
    controller_flags(flags, plan)
}

fn controller_flags(flags: Flags, plan: &InstallPlan) -> Flags {
    let ControllerChoice::Install(setup) = plan.controller() else {
        return flags;
    };
    let agents: Vec<String> = setup.agents().iter().map(AgentEndpoint::entry).collect();
    let operators: Vec<&str> = setup.operators().iter().map(Login::as_str).collect();
    flags
        .with("--with-controller", "")
        .with("--enroll-tags", &setup.enroll_tags())
        .with("--agents", &agents.join(","))
        .with("--operators", &operators.join(","))
}

/// The plan the record, if any, and the flags ask for: a flag replaces what the record says.
///
/// # Errors
///
/// Returns a [`UsageError`] for a missing or invalid setting. Without a record the flags must be
/// the required ones of `aegis install`.
pub fn plan(flags: &Flags, record: Option<&InstallRecord>) -> Result<InstallPlan, UsageError> {
    let recorded = record.map_or_else(Flags::default, record_flags);
    planned(&recorded.overlaid(flags), &no_credentials())
}

/// Render the stack files the record and the flags ask for on this host.
///
/// # Errors
///
/// Returns a [`RenderFailure`] for a bad flag or record, or a failed step.
pub async fn run(flags: &Flags) -> Result<RenderReport, RenderFailure> {
    let stacks = PathBuf::from(path_of(flags, "--stacks", DEFAULT_STACKS)?.as_str());
    let records = FileRecords::in_stacks(&stacks);
    let previous = records.load().await?;
    let plan = plan(flags, previous.as_ref())?;
    let checkout = PathBuf::from(plan.sources().checkout().as_str());
    let host = LocalHost::new(layout(&flags_for(&plan), checkout, stacks));
    let render = Render::new(host, records).with_events(Tracing);
    Ok(rendering(plan.host(), render.run(&plan, previous.as_ref())).await?)
}

/// The ssh key directory of `plan` as the flag `layout` reads, since a render may take it from
/// the record.
fn flags_for(plan: &InstallPlan) -> Flags {
    let flags = Flags::default().with("--state", plan.sources().state().as_str());
    match plan.sources().ssh_key_dir() {
        Some(directory) => flags.with("--ssh-key-dir", directory.as_str()),
        None => flags,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{Invocation, parse};

    fn flags(line: &str) -> Flags {
        let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        match parse(&words) {
            Ok(Invocation::Render(flags)) => flags,
            other => panic!("not a render: {other:?}"),
        }
    }

    const REQUIRED: &str =
        "render --repo git@host:r.git --host jao-server --controller https://c:7480";

    fn recorded() -> InstallRecord {
        let line = format!("{REQUIRED} --with-controller --enroll-tags tag:app --operators a@b.co");
        InstallRecord::from_plan(&plan(&flags(&line), None).unwrap())
    }

    #[test]
    fn without_a_record_the_flags_must_be_the_ones_install_requires() {
        let error = plan(&flags("render --host jao-server"), None).unwrap_err();
        assert_eq!(error, UsageError::Required("--repo"));
    }

    #[test]
    fn a_record_alone_is_enough_to_render() {
        let record = recorded();
        let plan = plan(&flags("render"), Some(&record)).unwrap();
        assert_eq!(&plan, record.plan());
    }

    #[test]
    fn a_flag_replaces_what_the_record_says_and_the_rest_stays() {
        let record = recorded();
        let plan = plan(&flags("render --host other-host"), Some(&record)).unwrap();
        assert_eq!(plan.host().as_str(), "other-host");
        assert_eq!(plan.sources(), record.plan().sources());
        assert_eq!(plan.controller(), record.plan().controller());
    }

    #[test]
    fn the_image_is_the_version_of_this_binary_not_the_recorded_one() {
        let record = recorded();
        let plan = plan(&flags("render"), Some(&record)).unwrap();
        assert_eq!(plan.image().as_str(), crate::VERSION);
    }

    #[test]
    fn a_record_carries_no_credentials() {
        let record = recorded();
        let credentials = match record.plan().controller() {
            ControllerChoice::Install(setup) => setup.credentials().expose().to_owned(),
            ControllerChoice::Skip => "the controller is recorded".to_owned(),
        };
        assert_eq!(credentials, "");
    }
}
