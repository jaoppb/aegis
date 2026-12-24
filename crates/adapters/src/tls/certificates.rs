//! The adapter that gets the node's certificate from the `tailscaled` local API.

use std::time::Duration;

use aegis_application::{OwnName, Reason};
use reqwest::StatusCode;
use rustls::sign::CertifiedKey;

use super::TlsError;
use super::presented::certified_from;
use crate::tailscale::{Answer, LocalApi, LocalApiError};

/// How long `tailscaled` may take: the first certificate of a name is issued by the certificate
/// authority, which takes seconds.
const CERT_TIMEOUT: Duration = Duration::from_secs(120);

/// The wording of a `500` that says the tailnet has HTTPS certificates turned off. It is read only
/// to choose the error, and the message is dropped.
const DISABLED_MARKER: &str = "does not support getting TLS certs";

/// Asks `tailscaled` for the certificate and key of the node's own name. Both come in one answer,
/// so the key never touches the disk.
#[derive(Debug, Clone)]
pub struct TailscaleCertificates {
    local: LocalApi,
}

impl TailscaleCertificates {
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

    /// The certificate and key for `name`, valid now.
    ///
    /// # Errors
    ///
    /// [`TlsError::Unavailable`] when `tailscaled` does not answer in time, [`TlsError::Denied`],
    /// [`TlsError::Disabled`] or [`TlsError::Refused`] when it refuses and [`TlsError::Unusable`]
    /// when what it answered is not a certificate and key.
    pub(super) async fn fetch(&self, name: &OwnName) -> Result<CertifiedKey, TlsError> {
        let target = format!("/localapi/v0/cert/{}?type=pair", name.as_str());
        let answer = self.local.get(&target, CERT_TIMEOUT).await;
        let unanswered = || TlsError::Unavailable(Reason::new(&"no answer on its socket"));
        certified_in(&answer.map_err(|_| unanswered())?)
    }
}

/// The certificate and key `tailscaled` answered, or why it did not. The body of a refusal is
/// dropped.
fn certified_in(answer: &Answer) -> Result<CertifiedKey, TlsError> {
    match answer.status() {
        StatusCode::OK => certified_from(answer.body()),
        StatusCode::FORBIDDEN => Err(TlsError::Denied),
        StatusCode::INTERNAL_SERVER_ERROR if says_disabled(answer.body()) => {
            Err(TlsError::Disabled)
        }
        _ => Err(TlsError::Refused),
    }
}

fn says_disabled(body: &[u8]) -> bool {
    String::from_utf8_lossy(body).contains(DISABLED_MARKER)
}
