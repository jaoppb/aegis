//! The `sops` CLI adapter that encrypts the controller's credentials to the host's age key. The
//! plaintext goes to `sops` on its stdin and the ciphertext comes back on stdout: neither touches
//! the disk, and nothing `sops` prints is ever kept in an error.

use std::time::Duration;

use aegis_application::{
    AgeRecipient, BootstrapError, Execute, FileText, ProcessOutput, ProcessRequest, Program,
    Reason, SecretEncryptor, Surroundings,
};
use aegis_domain::Secret;

use crate::cli;
use crate::tokio_runtime::TokioRunner;

/// How long one encryption may take.
const SOPS_TIMEOUT: Duration = Duration::from_mins(1);

/// The environment `sops` inherits, and nothing else.
const INHERITED: [&str; 3] = ["PATH", "HOME", "XDG_CONFIG_HOME"];

/// Encrypts with the `sops` executable of the `PATH`.
#[derive(Debug, Clone)]
pub struct SopsEncrypt<Run = TokioRunner> {
    runner: Run,
}

impl SopsEncrypt {
    /// Encrypt with the `sops` of the `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self::with_runner(TokioRunner::default())
    }
}

impl Default for SopsEncrypt {
    fn default() -> Self {
        Self::new()
    }
}

impl<Run> SopsEncrypt<Run> {
    /// Encrypt with the `sops` of the `PATH`, run by `runner`.
    #[must_use]
    pub const fn with_runner(runner: Run) -> Self {
        Self { runner }
    }
}

fn request(recipient: &AgeRecipient, input: &str) -> ProcessRequest {
    let request = ProcessRequest::new(Program::new("sops"), Surroundings::only(&INHERITED));
    let request = request.arguments(["--encrypt", "--age"]);
    request
        .argument(recipient.as_str())
        .arguments(["--input-type", "dotenv", "--output-type", "dotenv"])
        .argument("/dev/stdin")
        .in_directory("/")
        .input(input)
}

fn ciphertext(output: &ProcessOutput) -> Result<FileText, Reason> {
    cli::succeeded(output, "sops")?;
    let text = String::from_utf8(output.stdout().to_vec());
    text.map(FileText::new)
        .map_err(|_| Reason::new(&"sops printed text that is not UTF-8"))
}

impl<Run: Execute> SecretEncryptor for SopsEncrypt<Run> {
    async fn encrypt(
        &self,
        plaintext: &Secret,
        recipient: &AgeRecipient,
    ) -> Result<FileText, BootstrapError> {
        let request = request(recipient, plaintext.expose());
        let output = self.runner.execute(&request, SOPS_TIMEOUT).await;
        let output = output.map_err(BootstrapError::Encrypt)?;
        ciphertext(&output).map_err(BootstrapError::Encrypt)
    }
}
