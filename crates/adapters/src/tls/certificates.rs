//! The adapter that gets the node's certificate from `tailscale cert`.

use std::time::Duration;

use aegis_application::{Execute, OwnName, ProcessOutput, ProcessRequest, Program, Surroundings};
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

/// The certificate and key a finished `tailscale cert` printed, or why it did not.
fn certified_in(output: &ProcessOutput) -> Result<CertifiedKey, TlsError> {
    if output.exit().succeeded() {
        return certified_from(output.stdout());
    }
    Err(refusal_of(output.stderr()))
}

/// The refusal `stderr` of a failed `tailscale cert` stands for. The text is only looked at, never
/// kept: `tailscale` can print more than a reason.
fn refusal_of(stderr: &[u8]) -> TlsError {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if text.contains("access denied") {
        TlsError::Denied
    } else {
        TlsError::Refused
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
        certified_in(&output)
    }
}
