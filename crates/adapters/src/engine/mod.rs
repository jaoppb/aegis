//! The one client of the Docker Engine API, on a unix socket.
//!
//! Every plain Docker call of the adapters goes through [`Engine`], which keeps the daemon's
//! types inside this module's users and turns every failure into a [`Fault`] of fixed text. A
//! request runs inside the [`Clock`] port, so dropping it cancels it.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aegis_application::Clock;
use bollard::{API_DEFAULT_VERSION, Docker};
use tokio::sync::OnceCell;

use crate::tokio_runtime::TokioClock;

mod containers;
mod endpoint;
mod exec;
mod fault;
mod throwaway;
mod volumes;

pub(crate) use containers::{
    Filter, PROJECT_LABEL, SERVICE_LABEL, exit_code, health, image, label, status,
};
pub use endpoint::{DockerEndpointError, docker_socket_from_environment};
pub(crate) use exec::Exec;
pub(crate) use fault::Fault;
pub(crate) use throwaway::Throwaway;

/// bollard's own request timeout, in seconds: above every limit a call is given, so only the
/// [`Clock`] decides.
const CLIENT_SECONDS: u64 = 5 * 60 * 60;

/// How long connecting and agreeing on an API version may take.
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(30);

/// Asks the Docker daemon at one unix socket.
#[derive(Debug, Clone)]
pub(crate) struct Engine<Time = TokioClock> {
    socket: Result<PathBuf, DockerEndpointError>,
    clock: Time,
    client: Arc<OnceCell<Docker>>,
}

impl Engine {
    /// The daemon `DOCKER_HOST` names. An endpoint that is not supported fails every call.
    pub(crate) fn from_environment() -> Self {
        Self::reaching(docker_socket_from_environment(), TokioClock)
    }

    /// The daemon at `socket`.
    pub(crate) fn at<Socket: Into<PathBuf>>(socket: Socket) -> Self {
        Self::reaching(Ok(socket.into()), TokioClock)
    }
}

impl<Time> Engine<Time> {
    fn reaching(socket: Result<PathBuf, DockerEndpointError>, clock: Time) -> Self {
        Self {
            socket,
            clock,
            client: Arc::default(),
        }
    }

    /// The same daemon, with `clock` deciding when a call has taken too long.
    pub(crate) fn with_clock<Other>(self, clock: Other) -> Engine<Other> {
        Engine {
            socket: self.socket,
            clock,
            client: self.client,
        }
    }
}

/// A client of the daemon at `socket`, on the API version both sides speak.
async fn connect(socket: &Path) -> Result<Docker, Fault> {
    let path = socket.to_string_lossy();
    let client = Docker::connect_with_unix(&path, CLIENT_SECONDS, API_DEFAULT_VERSION)
        .map_err(|_| Fault::Unreachable(socket.to_path_buf()))?;
    client.negotiate_version().await.map_err(Fault::from)
}

impl<Time: Clock + Sync> Engine<Time> {
    async fn client(&self) -> Result<Docker, Fault> {
        let socket = self.socket.as_deref().map_err(Clone::clone)?;
        let connected = self.client.get_or_try_init(|| connect(socket));
        connected.await.cloned()
    }

    /// Run the request `call` makes with the client, for at most `limit`.
    pub(crate) async fn ask<Answer, Call, Work>(
        &self,
        limit: Duration,
        call: Call,
    ) -> Result<Answer, Fault>
    where
        Call: FnOnce(Docker) -> Work + Send,
        Work: Future<Output = Result<Answer, bollard::errors::Error>> + Send,
        Answer: Send,
    {
        let client = self.bounded(HANDSHAKE_LIMIT, self.client()).await??;
        let answered = self.bounded(limit, call(client)).await?;
        answered.map_err(Fault::from)
    }

    /// `work`, or a [`Fault`] once `limit` passes.
    pub(crate) async fn bounded<Work>(
        &self,
        limit: Duration,
        work: Work,
    ) -> Result<Work::Output, Fault>
    where
        Work: Future + Send,
        Work::Output: Send,
    {
        // Boxed: engine calls nest, and unboxed their futures overflow a thread's stack.
        let done = self.clock.timeout(limit, Box::pin(work)).await;
        done.map_err(|_| Fault::Elapsed(limit))
    }
}
