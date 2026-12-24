//! Logging on `tracing`: the adapter that turns the decisions of the use cases into events, and
//! the subscriber the binaries install, with its level and format taken from the environment.
//!
//! An event carries identifiers, counts and fixed kinds only (see [`aegis_application::Events`]),
//! so nothing here can log a secret or the output of `sops`, `tailscale` or `docker`.

use std::future::Future;

use aegis_application::{
    ApprovalEvent, Event, Events, InstallEvent, LookEvent, ReconcileEvent, RenderEvent, SyncEvent,
    TailnetEvent, UpdateEvent,
};
use aegis_domain::HostName;
use tracing::Instrument;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::FmtSpan;

/// The environment variable with the log filter, in `tracing` directive syntax.
pub const FILTER_VARIABLE: &str = "AEGIS_LOG";

/// The environment variable with the log format, `human` or `json`.
pub const FORMAT_VARIABLE: &str = "AEGIS_LOG_FORMAT";

/// The target of every event the use cases report.
pub const EVENT_TARGET: &str = "aegis::events";

/// Why logging could not be set up.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoggingError {
    /// `AEGIS_LOG` is not a valid filter.
    #[error("{FILTER_VARIABLE} is not a valid log filter: {value:?}")]
    Filter {
        /// The rejected value.
        value: String,
    },
    /// `AEGIS_LOG_FORMAT` is neither `human` nor `json`.
    #[error("{FORMAT_VARIABLE} must be `human` or `json`, not {value:?}")]
    Format {
        /// The rejected value.
        value: String,
    },
    /// A subscriber is already installed in this process.
    #[error("a log subscriber is already installed")]
    Installed,
}

/// The log level a binary starts with when `AEGIS_LOG` is unset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Defaults {
    /// The agent and the controller: `info`.
    Service,
    /// The command line: `warn`, so a command prints only what it is asked for.
    Cli,
}

impl Defaults {
    const fn filter(self) -> &'static str {
        match self {
            Self::Service => "info",
            Self::Cli => "warn",
        }
    }
}

/// How a log line is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Text for a person reading a terminal.
    Human,
    /// One JSON object per line.
    Json,
}

/// The validated logging configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    directives: String,
    format: Format,
}

impl Settings {
    /// The filter directives, such as `info,aegis_adapters=debug`.
    #[must_use]
    pub fn directives(&self) -> &str {
        &self.directives
    }

    /// The format of a line.
    #[must_use]
    pub const fn format(&self) -> Format {
        self.format
    }
}

/// The settings for the values of `AEGIS_LOG` and `AEGIS_LOG_FORMAT`, each `None` when unset.
///
/// # Errors
///
/// Returns a [`LoggingError`] naming the variable whose value is not valid.
pub fn settings(
    log: Option<&str>,
    format: Option<&str>,
    defaults: Defaults,
) -> Result<Settings, LoggingError> {
    let directives = log.unwrap_or_else(|| defaults.filter());
    EnvFilter::try_new(directives).map_err(|_| LoggingError::Filter {
        value: directives.to_owned(),
    })?;
    Ok(Settings {
        directives: directives.to_owned(),
        format: format_of(format)?,
    })
}

fn format_of(format: Option<&str>) -> Result<Format, LoggingError> {
    match format {
        None | Some("human") => Ok(Format::Human),
        Some("json") => Ok(Format::Json),
        Some(other) => Err(LoggingError::Format {
            value: other.to_owned(),
        }),
    }
}

/// Install the process-wide subscriber, configured from the environment. Lines go to standard
/// error without colours, and spans report how long they took when they close.
///
/// # Errors
///
/// Returns a [`LoggingError`] when a variable holds an invalid value or a subscriber is already
/// installed.
pub fn install(defaults: Defaults) -> Result<(), LoggingError> {
    let log = std::env::var(FILTER_VARIABLE).ok();
    let format = std::env::var(FORMAT_VARIABLE).ok();
    let chosen = settings(log.as_deref(), format.as_deref(), defaults)?;
    let filter = EnvFilter::try_new(chosen.directives()).map_err(|_| LoggingError::Filter {
        value: chosen.directives().to_owned(),
    })?;
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_span_events(FmtSpan::CLOSE);
    let installed = match chosen.format() {
        Format::Human => builder.try_init(),
        Format::Json => builder.json().try_init(),
    };
    installed.map_err(|_| LoggingError::Installed)
}

/// Logs each decision a use case reports, at a level fixed per kind of event.
#[derive(Debug, Clone, Copy)]
pub struct Tracing;

impl Events for Tracing {
    fn record(&self, event: &Event) {
        match event {
            Event::Reconcile(each) => reconciled(each),
            Event::Look(each) => looked(each),
            Event::Sync(each) => synced(each),
            Event::Install(each) => installed(each),
            Event::Render(each) => rendered(each),
            Event::Approval(each) => approval(each),
            Event::Tailnet(each) => tailnet(each),
            Event::Updates(each) => updates(*each),
        }
    }
}

fn reconciled(event: &ReconcileEvent) {
    match event {
        ReconcileEvent::Deployed { .. }
        | ReconcileEvent::DeployFailed { .. }
        | ReconcileEvent::Rejected { .. }
        | ReconcileEvent::Recovered { .. }
        | ReconcileEvent::RecoveryFailed { .. } => deployed(event),
        _ => removed(event),
    }
}

fn deployed(event: &ReconcileEvent) {
    match event {
        ReconcileEvent::Deployed { directory } => {
            tracing::info!(target: EVENT_TARGET, %directory, "stack deployed");
        }
        ReconcileEvent::DeployFailed { directory } => {
            tracing::warn!(target: EVENT_TARGET, %directory, "stack failed to deploy");
        }
        ReconcileEvent::Rejected {
            directory,
            violations,
        } => {
            let count = violations.get();
            tracing::warn!(target: EVENT_TARGET, %directory, count, "stack rejected");
        }
        _ => recovered(event),
    }
}

fn recovered(event: &ReconcileEvent) {
    match event {
        ReconcileEvent::Recovered { directory } => {
            tracing::info!(target: EVENT_TARGET, %directory, "interrupted stack applied again");
        }
        ReconcileEvent::RecoveryFailed { directory } => {
            tracing::warn!(target: EVENT_TARGET, %directory, "interrupted stack not recovered");
        }
        _ => {}
    }
}

fn removed(event: &ReconcileEvent) {
    match event {
        ReconcileEvent::PurgeRefused { directory, reason } => {
            tracing::warn!(target: EVENT_TARGET, %directory, reason = ?reason, "purge refused");
        }
        ReconcileEvent::PurgeDeferred { directory } => {
            tracing::warn!(target: EVENT_TARGET, %directory, "purge deferred: paths unverifiable");
        }
        ReconcileEvent::NodeHeld { directory, node } => {
            tracing::info!(target: EVENT_TARGET, %directory, %node, "node kept by another stack");
        }
        ReconcileEvent::Purged { directory, outcome } => {
            tracing::info!(target: EVENT_TARGET, %directory, outcome = ?outcome, "purge ended");
        }
        _ => swept(event),
    }
}

fn swept(event: &ReconcileEvent) {
    match event {
        ReconcileEvent::SweepSkipped { cause } => {
            tracing::info!(target: EVENT_TARGET, cause = ?cause, "orphan sweep skipped");
        }
        ReconcileEvent::Swept { projects } => {
            let count = projects.get();
            tracing::info!(target: EVENT_TARGET, count, "orphan sweep done");
        }
        _ => {}
    }
}

fn updates(event: UpdateEvent) {
    match event {
        UpdateEvent::AwaitingCommit => {
            tracing::info!(target: EVENT_TARGET, "update check waiting for the first commit");
        }
    }
}

fn looked(event: &LookEvent) {
    match event {
        LookEvent::Loaded { commit, rejected } => {
            let count = rejected.get();
            tracing::info!(target: EVENT_TARGET, %commit, count, "commit loaded");
        }
        LookEvent::Unloadable { commit, violations } => {
            let count = violations.get();
            tracing::warn!(target: EVENT_TARGET, %commit, count, "commit unloadable");
        }
        LookEvent::Unreachable => {
            tracing::warn!(target: EVENT_TARGET, "remote unreachable");
        }
    }
}

fn synced(event: &SyncEvent) {
    match event {
        SyncEvent::Skipped { host, kind } => {
            tracing::debug!(target: EVENT_TARGET, %host, kind = ?kind, "agent call skipped");
        }
        SyncEvent::Recorded { host } => {
            tracing::info!(target: EVENT_TARGET, %host, "report recorded");
        }
        SyncEvent::Failed { host, kind } => {
            tracing::warn!(target: EVENT_TARGET, %host, kind = ?kind, "agent call failed");
        }
    }
}

fn approval(event: &ApprovalEvent) {
    match event {
        ApprovalEvent::Waiting {
            host,
            stack,
            node,
            kind,
        } => {
            tracing::warn!(target: EVENT_TARGET, %host, %stack, %node, kind = ?kind, "advertised routes wait for approval");
        }
    }
}

fn tailnet(event: &TailnetEvent) {
    match event {
        TailnetEvent::MintFailed {
            host,
            stack,
            node,
            cause,
        } => {
            tracing::warn!(target: EVENT_TARGET, %host, %stack, %node, cause = ?cause, "tailscale refused to mint a key");
        }
        TailnetEvent::PurgeFailed { host, node, cause } => {
            tracing::warn!(target: EVENT_TARGET, %host, %node, cause = ?cause, "tailscale did not delete a node");
        }
        TailnetEvent::ApprovalsUnread { cause } => {
            tracing::warn!(target: EVENT_TARGET, cause = ?cause, "tailscale did not answer the approval read");
        }
        _ => retagging(event),
    }
}

/// The events of the pass that sets the tags of devices.
fn retagging(event: &TailnetEvent) {
    match event {
        TailnetEvent::Retagged { host, stack, node } => {
            tracing::info!(target: EVENT_TARGET, %host, %stack, %node, "tailscale tags set");
        }
        TailnetEvent::TagsNotAllowed { host, stack, node } => {
            tracing::warn!(target: EVENT_TARGET, %host, %stack, %node, "tailscale tags differ and are not allowed for stack nodes");
        }
        TailnetEvent::RetagFailed {
            host,
            stack,
            node,
            cause,
        } => {
            tracing::warn!(target: EVENT_TARGET, %host, %stack, %node, cause = ?cause, "tailscale did not set the tags");
        }
        TailnetEvent::DevicesUnread { cause } => {
            tracing::warn!(target: EVENT_TARGET, cause = ?cause, "tailscale did not answer the device read");
        }
        _ => {}
    }
}

fn installed(event: &InstallEvent) {
    match event {
        InstallEvent::Prepared { stack, files, node } => {
            tracing::info!(target: EVENT_TARGET, %stack, files = ?files, node = ?node, "stack prepared");
        }
        InstallEvent::StartSkipped { stack } => {
            tracing::info!(target: EVENT_TARGET, %stack, "start skipped: already running");
        }
        InstallEvent::Started { stack } => {
            tracing::info!(target: EVENT_TARGET, %stack, "stack started");
        }
    }
}

fn rendered(event: &RenderEvent) {
    match event {
        RenderEvent::Rendered { stack, files } => {
            tracing::info!(target: EVENT_TARGET, %stack, files = ?files, "stack rendered");
        }
        RenderEvent::RecordKept { state } => {
            tracing::info!(target: EVENT_TARGET, state = ?state, "install record kept");
        }
    }
}

/// Run `work`, the render of `host`, inside a `render` span, so the events and the IO spans of its
/// steps nest under it.
pub async fn rendering<Work: Future>(host: &HostName, work: Work) -> Work::Output {
    work.instrument(tracing::info_span!("render", %host)).await
}

/// Run `work`, the install of `host`, inside an `install` span, so the events and the IO spans
/// of its steps nest under it.
pub async fn installing<Work: Future>(host: &HostName, work: Work) -> Work::Output {
    work.instrument(tracing::info_span!("install", %host)).await
}
