//! The adapter of the [`OwnNameSource`] port: `status` of the `tailscaled` local API, and the
//! wrapper that keeps what it read for a minute.

use std::time::Duration;

use aegis_application::{OwnNameSource, OwnNames, OwnNamesError, Reason};
use reqwest::StatusCode;
use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::tailscale::{Answer, LocalApi, LocalApiError};

/// How long `tailscaled` may take before the reading counts as failed.
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a reading is reused.
const LIFETIME: Duration = Duration::from_secs(60);

/// The status of the own node alone: no peer is listed.
const STATUS_TARGET: &str = "/localapi/v0/status?peers=false";

/// Reads the own node of the tailnet by asking the local `tailscaled`. Only the own node's name
/// and addresses are parsed.
#[derive(Debug, Clone)]
pub struct TailscaleStatus {
    local: LocalApi,
}

impl TailscaleStatus {
    /// The adapter that asks the `tailscaled` of the environment.
    ///
    /// # Errors
    ///
    /// The [`LocalApiError`] of [`LocalApi::from_environment`].
    pub fn new() -> Result<Self, LocalApiError> {
        LocalApi::from_environment().map(Self::asking)
    }

    /// The adapter that asks `local`.
    #[must_use]
    pub const fn asking(local: LocalApi) -> Self {
        Self { local }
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

fn unreadable(what: &'static str) -> OwnNamesError {
    OwnNamesError::Unavailable(Reason::new(&what))
}

/// The names the JSON of the status gives its own node. The text of a failure is dropped: it can
/// hold what `tailscaled` answered.
fn names_of(json: &[u8]) -> Result<OwnNames, OwnNamesError> {
    let status: Status = serde_json::from_slice(json)
        .map_err(|_| unreadable("the status of tailscaled is not readable"))?;
    let node = status.node.ok_or_else(|| unreadable("no own node"))?;
    let addresses = node.addresses.unwrap_or_default();
    let full = node.name.filter(|name| !name.is_empty());
    Ok(OwnNames::of_node(
        full.as_deref(),
        addresses.iter().map(String::as_str),
    ))
}

/// The names of the status `tailscaled` answered; the body of a refusal is dropped.
fn names_in(answer: &Answer) -> Result<OwnNames, OwnNamesError> {
    match answer.status() {
        StatusCode::OK => names_of(answer.body()),
        _ => Err(unreadable("tailscaled refused the status")),
    }
}

impl OwnNameSource for TailscaleStatus {
    async fn read(&self) -> Result<OwnNames, OwnNamesError> {
        let answer = self.local.get(STATUS_TARGET, STATUS_TIMEOUT).await;
        let answer = answer.map_err(|_| unreadable("tailscaled cannot be reached"))?;
        names_in(&answer)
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
