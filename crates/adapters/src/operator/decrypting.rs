//! Decrypting an archive on its way from the agent to the agent: the encrypted archive is read
//! from the download, decrypted on a thread of its own and sent on as the body of the upload, so
//! the whole archive is never held in memory and the plain bytes are never written to a disk of
//! this machine.

use std::future::Future;
use std::io::{Read, Write};
use std::sync::Arc;

use aegis_api::version_1::Restoration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::identity::Identity;
use super::restore_error::RestoreError;
use crate::api::ClientError;

/// How many chunks wait between two stages.
const DEPTH: usize = 8;

/// How much plain data is gathered before it is sent on.
const BATCH: usize = 64 * 1024;

/// An archive could not be decrypted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct DecryptFailure(String);

fn failure(cause: &impl std::fmt::Display) -> DecryptFailure {
    DecryptFailure(format!("cannot decrypt the archive: {cause}"))
}

/// The plain chunks, or the error that stopped the decryption.
pub(super) type Plain = Result<Vec<u8>, std::io::Error>;

/// Reads the encrypted chunks of a channel as a byte stream.
struct ChannelReader {
    chunks: mpsc::Receiver<Vec<u8>>,
    pending: std::collections::VecDeque<u8>,
}

impl Read for ChannelReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let missing = self.pending.is_empty();
        let next = missing.then(|| self.chunks.blocking_recv());
        self.pending.extend(next.flatten().unwrap_or_default());
        self.pending.read(buffer)
    }
}

/// Sends what is written to it as chunks.
struct ChannelWriter {
    chunks: mpsc::Sender<Plain>,
}

impl Write for ChannelWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let sent = self.chunks.blocking_send(Ok(bytes.to_vec()));
        sent.map_err(|_| std::io::ErrorKind::BrokenPipe)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Decrypt what arrives on `cipher` with `identity` into `plain`. A failure is also sent down
/// `plain`, so the upload is cut short instead of ending as a complete archive.
fn decrypt(
    cipher: mpsc::Receiver<Vec<u8>>,
    plain: &mpsc::Sender<Plain>,
    identity: &Identity,
) -> Result<(), DecryptFailure> {
    let outcome = copy_plain(cipher, plain, identity);
    if let Err(cause) = &outcome {
        plain
            .blocking_send(Err(std::io::Error::other(cause.to_string())))
            .ok();
    }
    outcome
}

fn copy_plain(
    cipher: mpsc::Receiver<Vec<u8>>,
    plain: &mpsc::Sender<Plain>,
    identity: &Identity,
) -> Result<(), DecryptFailure> {
    let reader = ChannelReader {
        chunks: cipher,
        pending: std::collections::VecDeque::new(),
    };
    let decryptor = age::Decryptor::new(reader).map_err(|cause| failure(&cause))?;
    let mut opened = decryptor
        .decrypt(identity.references())
        .map_err(|cause| failure(&cause))?;
    let writer = ChannelWriter {
        chunks: plain.clone(),
    };
    let mut batched = std::io::BufWriter::with_capacity(BATCH, writer);
    std::io::copy(&mut opened, &mut batched).map_err(|cause| failure(&cause))?;
    batched.flush().map_err(|cause| failure(&cause))
}

/// Whether the download has more to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relayed {
    More,
    Done,
}

/// Pass the next chunk of the download on to the decryption. The download is done at its end, and
/// when the decryption has stopped listening (it failed, which is reported on its own).
async fn relay(
    response: &mut reqwest::Response,
    cipher: &mpsc::Sender<Vec<u8>>,
) -> Result<Relayed, ClientError> {
    let Some(chunk) = response.chunk().await? else {
        return Ok(Relayed::Done);
    };
    let sent = cipher.send(chunk.to_vec()).await;
    Ok(sent.map_or(Relayed::Done, |()| Relayed::More))
}

async fn feed(
    mut response: reqwest::Response,
    cipher: mpsc::Sender<Vec<u8>>,
) -> Result<(), ClientError> {
    while relay(&mut response, &cipher).await? == Relayed::More {}
    Ok(())
}

/// The decryption in progress: where the encrypted chunks go in, where the plain ones come out and
/// the thread that does the work.
pub(super) struct Pipeline {
    cipher: mpsc::Sender<Vec<u8>>,
    plain: mpsc::Receiver<Plain>,
    worker: JoinHandle<Result<(), DecryptFailure>>,
}

impl Pipeline {
    /// Start decrypting with `identity`.
    pub(super) fn start(identity: Arc<Identity>) -> Self {
        let (cipher, encrypted) = mpsc::channel(DEPTH);
        let (sender, plain) = mpsc::channel(DEPTH);
        let worker = tokio::task::spawn_blocking(move || decrypt(encrypted, &sender, &identity));
        Self {
            cipher,
            plain,
            worker,
        }
    }

    /// Feed the `download` through the decryption and hand the plain archive to `upload` as the
    /// body of a request. A decryption that failed is what is reported, before whatever the cut
    /// short upload says.
    pub(super) async fn run<Send, Upload>(
        self,
        download: reqwest::Response,
        upload: Send,
    ) -> Result<Restoration, RestoreError>
    where
        Send: FnOnce(reqwest::Body) -> Upload,
        Upload: Future<Output = Result<Restoration, ClientError>>,
    {
        let body = reqwest::Body::wrap_stream(unfold(self.plain));
        let (fed, uploaded) = tokio::join!(feed(download, self.cipher), upload(body));
        let worked = self.worker.await;
        let decrypted = worked.map_err(|_| failure(&"the decryption stopped"))?;
        decrypted?;
        fed.map_err(RestoreError::Controller)?;
        uploaded.map_err(RestoreError::Controller)
    }
}

/// The plain chunks as a stream.
fn unfold(
    plain: mpsc::Receiver<Plain>,
) -> impl futures_util::Stream<Item = Plain> + Send + 'static {
    let step = |mut chunks: mpsc::Receiver<Plain>| async move {
        chunks.recv().await.map(|chunk| (chunk, chunks))
    };
    futures_util::stream::unfold(plain, step)
}
