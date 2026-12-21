//! The node's certificate, fetched once and then kept fresh.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use aegis_application::{Execute, OwnName, OwnNameSource};
use rustls::ServerConfig;

use super::presented::Presented;
use super::{TailscaleCertificates, TlsError};
use crate::tokio_runtime::TokioRunner;

/// How long a certificate is kept before asking for another. `tailscale` serves the cached one
/// until it is within a month of its end, so most renewals cost nothing.
const RENEW_EVERY: Duration = Duration::from_hours(12);

/// How long after a failed renewal the next one is tried. The certificate being served stays valid
/// for weeks, so a failure is no outage.
const RETRY_AFTER: Duration = Duration::from_hours(1);

/// The certificate of one node and what is needed to renew it.
#[derive(Debug, Clone)]
pub struct TlsServing<Run = TokioRunner> {
    certificates: TailscaleCertificates<Run>,
    presented: Presented,
    name: OwnName,
}

impl<Run: Execute> TlsServing<Run> {
    /// Read the node's full `MagicDNS` name from `names` and get its certificate.
    ///
    /// # Errors
    ///
    /// A [`TlsError`] when the name cannot be read, the node has none, or its certificate cannot
    /// be had. The controller does not start without it.
    pub async fn start(
        names: &(impl OwnNameSource + Sync),
        certificates: TailscaleCertificates<Run>,
    ) -> Result<Self, TlsError> {
        let full = names.read().await?.full_name();
        let name = full.ok_or(TlsError::Unnamed)?;
        let certified = certificates.fetch(&name).await?;
        Ok(Self {
            certificates,
            presented: Presented::new(certified),
            name,
        })
    }

    /// The node's full name, which a client dials and the certificate is for.
    #[must_use]
    pub const fn name(&self) -> &OwnName {
        &self.name
    }

    /// The server configuration whose certificate follows every renewal: `http/1.1` over TLS 1.2
    /// and 1.3, no client certificate.
    ///
    /// # Errors
    ///
    /// [`TlsError::Unusable`] when the crypto provider offers no protocol version.
    pub fn config(&self) -> Result<Arc<ServerConfig>, TlsError> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| TlsError::Unusable)?;
        let resolver = Arc::new(self.presented.clone());
        let mut config = builder.with_no_client_auth().with_cert_resolver(resolver);
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }

    /// Ask for the certificate again and present it from the next handshake on. The renewal loop
    /// of [`Self::keep_fresh`] does this twice a day.
    ///
    /// # Errors
    ///
    /// The [`TlsError`] of the fetch; the certificate being presented stays.
    pub async fn renew(&self) -> Result<(), TlsError> {
        let certified = self.certificates.fetch(&self.name).await?;
        self.presented.replace(certified);
        Ok(())
    }

    /// Renew every twelve hours, and retry every hour after a failure, for as long as the
    /// controller runs. A failure keeps the certificate being served and logs a kind only.
    pub async fn keep_fresh(&self) -> Infallible {
        renewing(self).await
    }

    async fn renewal_wait(&self) -> Duration {
        self.renew()
            .await
            .map_or_else(|_| failed_renewal(), |()| RENEW_EVERY)
    }
}

async fn renewing<Run: Execute>(serving: &TlsServing<Run>) -> Infallible {
    let mut wait = RENEW_EVERY;
    loop {
        tokio::time::sleep(wait).await;
        wait = serving.renewal_wait().await;
    }
}

fn failed_renewal() -> Duration {
    tracing::warn!(kind = "certificate_renewal_failed", "certificate renewal");
    RETRY_AFTER
}
