//! The adapter of the [`OwnNameSource`] port: `tailscale status --json --peers=false`, and the
//! wrapper that keeps what it read for a minute.

use std::time::Duration;

use aegis_application::{
    Execute, OwnNameSource, OwnNames, OwnNamesError, ProcessOutput, ProcessRequest, Program,
    Reason, Surroundings,
};
use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::tokio_runtime::TokioRunner;

/// How long the CLI may take before the reading counts as failed.
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a reading is reused.
const LIFETIME: Duration = Duration::from_secs(60);

/// Reads the own node of the tailnet by running the `tailscale` CLI, which asks the local daemon.
/// Only the own node's name and addresses are parsed; no peer is listed.
#[derive(Debug, Clone)]
pub struct TailscaleStatus<Run = TokioRunner> {
    program: String,
    runner: Run,
}

impl TailscaleStatus {
    /// The adapter that runs `tailscale` from the `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self::with_runner("tailscale", TokioRunner::default())
    }
}

impl Default for TailscaleStatus {
    fn default() -> Self {
        Self::new()
    }
}

impl<Run> TailscaleStatus<Run> {
    /// The adapter that runs the `program` executable with `runner`.
    #[must_use]
    pub fn with_runner(program: impl Into<String>, runner: Run) -> Self {
        Self {
            program: program.into(),
            runner,
        }
    }
}

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "Self")]
    node: Option<Node>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "DNSName")]
    name: Option<String>,
    #[serde(rename = "TailscaleIPs")]
    addresses: Option<Vec<String>>,
}

/// The names the JSON of `tailscale status --json` gives its own node. The text of a failure is
/// dropped: it can hold what `tailscale` printed.
fn names_of(output: &ProcessOutput) -> Result<OwnNames, OwnNamesError> {
    let unreadable = |what: &'static str| OwnNamesError::Unavailable(Reason::new(&what));
    if !output.exit().succeeded() {
        return Err(unreadable("tailscale status failed"));
    }
    let status: Status = serde_json::from_slice(output.stdout())
        .map_err(|_| unreadable("tailscale status is not readable"))?;
    let node = status.node.ok_or_else(|| unreadable("no own node"))?;
    let addresses = node.addresses.unwrap_or_default();
    let full = node.name.filter(|name| !name.is_empty());
    Ok(OwnNames::of_node(
        full.as_deref(),
        addresses.iter().map(String::as_str),
    ))
}

impl<Run: Execute> OwnNameSource for TailscaleStatus<Run> {
    async fn read(&self) -> Result<OwnNames, OwnNamesError> {
        let request = ProcessRequest::new(Program::new(&self.program), Surroundings::everything());
        let request = request.arguments(["status", "--json", "--peers=false"]);
        let finished = self.runner.execute(&request, STATUS_TIMEOUT).await;
        let output = finished.map_err(OwnNamesError::Unavailable)?;
        names_of(&output)
    }
}

/// A reading and when it was made.
struct Kept {
    names: OwnNames,
    made: Instant,
}

/// Keeps what `source` read for a lifetime. The reading is lazy; one caller at a time refreshes
/// it while the others wait for that answer; a failure is never kept, so the next caller reads
/// again.
pub struct Remembered<Source> {
    source: Source,
    lifetime: Duration,
    kept: Mutex<Option<Kept>>,
}

impl<Source> std::fmt::Debug for Remembered<Source> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Remembered")
    }
}

impl<Source> Remembered<Source> {
    /// `source`, read at most once a minute.
    #[must_use]
    pub fn new(source: Source) -> Self {
        Self::lasting(source, LIFETIME)
    }

    /// `source`, read at most once per `lifetime`.
    #[must_use]
    pub fn lasting(source: Source, lifetime: Duration) -> Self {
        Self {
            source,
            lifetime,
            kept: Mutex::new(None),
        }
    }
}

impl<Source: OwnNameSource + Sync> Remembered<Source> {
    /// The reading in `kept` while it lasts.
    fn fresh(&self, kept: Option<&Kept>) -> Option<OwnNames> {
        let lasting = kept
            .as_ref()
            .filter(|each| each.made.elapsed() < self.lifetime);
        lasting.map(|each| each.names.clone())
    }

    /// Read again and keep the answer, unless it failed.
    async fn refresh(&self, kept: &mut Option<Kept>) -> Result<OwnNames, OwnNamesError> {
        let read = self.source.read().await;
        *kept = read.as_ref().ok().map(|names| Kept {
            names: names.clone(),
            made: Instant::now(),
        });
        read
    }
}

impl<Source: OwnNameSource + Sync> OwnNameSource for Remembered<Source> {
    async fn read(&self) -> Result<OwnNames, OwnNamesError> {
        let mut kept = self.kept.lock().await;
        match self.fresh(kept.as_ref()) {
            Some(names) => Ok(names),
            None => self.refresh(&mut kept).await,
        }
    }
}
