//! The one client of the Docker Engine API, on a unix socket.
//!
//! Every plain Docker call of the adapters goes through [`Engine`], which keeps the daemon's
//! types inside this module's users and turns every failure into a [`Fault`] of fixed text. A
//! request runs inside the [`Clock`] port, so dropping it cancels it.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aegis_application::Clock;
use bollard::models::{ContainerCreateBody, ContainerInspectResponse};
use bollard::{API_DEFAULT_VERSION, Docker};
use tokio::sync::OnceCell;

use crate::tokio_runtime::TokioClock;

mod containers;
mod endpoint;
mod exec;
mod fault;
mod throwaway;
mod volumes;

pub use endpoint::{DockerEndpointError, docker_socket_from_environment};

/// bollard's own request timeout, in seconds: above every limit a call is given, so only the
/// [`Clock`] decides.
const CLIENT_SECONDS: u64 = 5 * 60 * 60;

/// How long connecting and agreeing on an API version may take.
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(30);

/// Asks the Docker daemon at one unix socket.
#[derive(Debug, Clone)]
pub struct Engine<Time = TokioClock> {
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
    pub(crate) fn listening_on<Socket: Into<PathBuf>>(socket: Socket) -> Self {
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
    client.negotiate_version().await.map_err(Fault::of_client)
}

impl<Time: Clock + Sync> Engine<Time> {
    /// The client, connected on first use.
    pub(crate) async fn client(&self) -> Result<Docker, Fault> {
        let socket = self.socket.as_deref().map_err(Clone::clone)?;
        let connected = self.client.get_or_try_init(|| connect(socket));
        self.bounded(HANDSHAKE_LIMIT, connected).await?.cloned()
    }

    /// The answer of the daemon to `request`, waiting at most `limit`.
    pub(crate) async fn answer<Answer, Request>(
        &self,
        limit: Duration,
        request: Request,
    ) -> Result<Answer, Fault>
    where
        Request: Future<Output = Result<Answer, bollard::errors::Error>> + Send,
        Answer: Send,
    {
        let answered = self.bounded(limit, request).await?;
        answered.map_err(Fault::of_client)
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

/// The label Compose puts on everything a project creates.
pub const PROJECT_LABEL: &str = "com.docker.compose.project";

/// The label Compose puts on the containers of a service.
pub const SERVICE_LABEL: &str = "com.docker.compose.service";

/// Which containers to list, the running ones only unless stopped ones are asked for too.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    criteria: HashMap<&'static str, Vec<String>>,
    states: States,
}

/// Which states a container may be in to be listed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum States {
    #[default]
    Running,
    Every,
}

/// What the daemon says about one container.
#[derive(Debug, Clone, Copy)]
pub struct Inspected;

impl Inspected {
    /// The value of the label `name` of a container, empty when it has none.
    pub(crate) fn label<'found>(
        container: &'found ContainerInspectResponse,
        name: &str,
    ) -> &'found str {
        let config = container.config.as_ref();
        let labels = config.and_then(|config| config.labels.as_ref());
        labels
            .and_then(|labels| labels.get(name))
            .map_or("", String::as_str)
    }

    /// The image reference a container was made from, empty when unknown.
    pub(crate) fn image(container: &ContainerInspectResponse) -> &str {
        let config = container.config.as_ref();
        let image = config.and_then(|config| config.image.as_deref());
        image.unwrap_or_default()
    }

    /// The status word of a container (`running`, `exited`, ...), empty when unknown.
    pub(crate) fn status(container: &ContainerInspectResponse) -> String {
        let state = container.state.as_ref();
        let status = state.and_then(|state| state.status);
        status.map_or_else(String::new, |status| status.to_string())
    }

    /// The exit code of a container's last run.
    pub(crate) fn exit_code(container: &ContainerInspectResponse) -> i32 {
        let state = container.state.as_ref();
        let code = state.and_then(|state| state.exit_code).unwrap_or_default();
        i32::try_from(code).unwrap_or(i32::MAX)
    }

    /// The health of a container: `none` when it has no check.
    pub(crate) fn health(container: &ContainerInspectResponse) -> String {
        let state = container.state.as_ref();
        let health = state.and_then(|state| state.health.as_ref());
        let status = health.and_then(|health| health.status);
        let word = status.map_or_else(String::new, |status| status.to_string());
        Some(word)
            .filter(|word| !word.is_empty())
            .unwrap_or_else(|| "none".to_owned())
    }
}

/// The words to run in the container `container`.
#[derive(Debug, Clone)]
pub struct Exec {
    container: String,
    words: Vec<String>,
}

/// Why a call did not succeed.
#[derive(Debug, thiserror::Error)]
pub enum Fault {
    /// The environment names a daemon that is not supported.
    #[error(transparent)]
    Endpoint(#[from] DockerEndpointError),
    /// No daemon at the socket.
    #[error("cannot reach the Docker daemon at {}", .0.display())]
    Unreachable(PathBuf),
    /// The call took longer than its limit.
    #[error("the Docker daemon did not answer within {} seconds", .0.as_secs())]
    Elapsed(Duration),
    /// The daemon refused the request.
    #[error("the Docker daemon answered {status}")]
    Answered {
        /// The HTTP status.
        status: u16,
        /// What the daemon said.
        message: String,
    },
    /// The request did not complete.
    #[error("the request to the Docker daemon failed")]
    Failed,
}

/// What to run: the image, the command and the mounts.
#[derive(Debug, Clone)]
pub struct Throwaway {
    body: ContainerCreateBody,
    errors: Errors,
}

/// Whether what a failed command wrote on standard error is wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Errors {
    Ignored,
    Read,
}

/// A job and the time its run may take.
#[derive(Debug, Clone, Copy)]
struct Timed<'job> {
    job: &'job Throwaway,
    limit: Duration,
}

/// A container to create under a name and start.
#[derive(Debug, Clone)]
pub struct Named {
    name: String,
    body: ContainerCreateBody,
}

/// How a throw-away container ended.
#[derive(Debug, Clone)]
pub struct Finished {
    code: i64,
    stderr: String,
}
