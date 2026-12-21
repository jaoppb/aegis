//! The adapter that gets the node's certificate from `tailscale cert`.

use std::time::Duration;

use aegis_application::{Execute, OwnName, ProcessRequest, Program, Surroundings};
use rustls::sign::CertifiedKey;

use super::TlsError;
use super::presented::certified_from;
use crate::tokio_runtime::TokioRunner;

/// How long `tailscale cert` may take: the first certificate of a name is issued by the
/// certificate authority, which takes seconds.
const CERT_TIMEOUT: Duration = Duration::from_secs(120);

/// Runs `tailscale cert` for the node's own name. The certificate and the key are printed on the
/// standard output (`--cert-file - --key-file -`), so the key never touches the disk.
#[derive(Debug, Clone)]
pub struct TailscaleCertificates<Run = TokioRunner> {
    program: String,
    runner: Run,
}

impl TailscaleCertificates {
    /// The adapter that runs `tailscale` from the `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self::with_runner("tailscale", TokioRunner::default())
    }
}

impl Default for TailscaleCertificates {
    fn default() -> Self {
        Self::new()
    }
}

impl<Run> TailscaleCertificates<Run> {
    /// The adapter that runs the `program` executable with `runner`.
    #[must_use]
    pub fn with_runner(program: impl Into<String>, runner: Run) -> Self {
        Self {
            program: program.into(),
            runner,
        }
    }
}

impl<Run: Execute> TailscaleCertificates<Run> {
    /// The certificate and key for `name`, valid now.
    ///
    /// # Errors
    ///
    /// [`TlsError::Unavailable`] when `tailscale` cannot be run in time, [`TlsError::Refused`]
    /// when it fails and [`TlsError::Unusable`] when what it printed is not a certificate and key.
    pub(super) async fn fetch(&self, name: &OwnName) -> Result<CertifiedKey, TlsError> {
        let request = ProcessRequest::new(Program::new(&self.program), Surroundings::everything());
        let request =
            request.arguments(["cert", "--cert-file", "-", "--key-file", "-", name.as_str()]);
        let finished = self.runner.execute(&request, CERT_TIMEOUT).await;
        let output = finished.map_err(TlsError::Unavailable)?;
        let succeeded = output.exit().succeeded();
        succeeded.then_some(()).ok_or(TlsError::Refused)?;
        certified_from(output.stdout())
    }
}
