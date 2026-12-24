//! The agent's side of the API: `POST /v1/reconciliations` and the wiring of a full agent from its
//! environment.

use std::path::PathBuf;
use std::sync::Arc;

use aegis_api::version_1::{
    ProblemKind, RECONCILIATIONS_PATH, ReconcileRequest, Role, StatusReport,
};
use aegis_application::{
    Backups, Duty, OrphanSweep, Probe, Purge, Reconcile, ReconcileError, ReconcilePorts,
    Reconciler, RecordingCompose, Recovery, Remover, Repository, SecretStore, ServiceChecked,
    WhoIs,
};
use aegis_domain::{
    Capabilities, Capability, Ceiling, CommitSha, Device, Devices, Grant, HostName, HostPath,
    HostPaths, ProjectName, Report, ReservedStacks, StackName, ValueError,
};
use axum::extract::State;
use axum::extract::connect_info::Connected;
use axum::http::StatusCode;
use axum::routing::post;
use axum::serve::{IncomingStream, Listener};
use axum::{Json, Router};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tracing::Instrument;

mod marking;
mod startup;

pub use startup::{StartUp, reconcile_at_start};

use super::extract::Sent;
use super::refusal::{Refusal, internal, malformed};
use super::restoring;
use super::server::{
    Guard, LISTEN_VAR, ListenAddress, Routes, ServeError, listen_from, serve_routes, tailnet_lost,
    tls_for,
};
use super::upkeep::Upkeep;
use super::watching::{DEFAULT_INTERVAL, Looking, Watch};
use super::wire::status_report;
use super::{ApiClient, ControllerDesk};
use crate::http::BaseUrl;
use crate::logging::Tracing;
use crate::tls::{Served, TlsListener, TlsServing};
use crate::{
    ApplyingCompose, DecryptingCompose, DiscardingTeardown, DockerBackup, DockerCensus,
    DockerCompose, DockerContainers, DockerHosting, DockerProjects, DockerPurger, DockerRejoin,
    DockerStateProbe, FingerprintFiles, FsRepo, FsVault, GitCheckout, Guarded, HandingOffCompose,
    HostValues, Markers, RejoiningCompose, RollingBackCompose, SecretPorts, SerdeStackParser,
    SidecarCompose, SidecarPorts, SopsCheck, SopsDecrypt, SystemCalendar, TailscaleWhois,
    TmpfsStore,
};

/// The reserved stack whose deploys are rolled back when they leave it unhealthy.
const CONTROLLER_STACK: &str = "controller";

/// The compose runner of the agent: `docker-compose` behind the per-host SOPS decryption, with the
/// tailscale sidecar added to the stacks that expose a service, and the services that share a
/// sidecar's namespace restarted when the sidecar restarted outside Compose; a deploy that leaves a service created, dead, restarting or
/// exited with an error fails, naming the service. The agent's own stack
/// is handed to a detached helper instead of being recreated in the middle of a reconcile, and the
/// controller's stack is rolled back to its previous images when a deploy leaves it unhealthy. The
/// commit of each reserved stack that deploys is recorded, and so is the configuration hash of each
/// service a deploy leaves, for the probe that looks for drift between reconciles.
type Compose = HandingOffCompose<
    RecordingCompose<
        ApplyingCompose<
            RollingBackCompose<
                ServiceChecked<
                    RejoiningCompose<
                        SidecarCompose<
                            DecryptingCompose<DockerCompose, SopsDecrypt, TmpfsStore>,
                            DockerStateProbe,
                            ControllerDesk,
                            TmpfsStore,
                        >,
                        DockerRejoin,
                    >,
                    DockerContainers,
                >,
                DockerContainers,
            >,
        >,
        DockerCensus,
        FingerprintFiles,
    >,
    DockerHosting,
>;

/// The reconciler of the agent, which first applies again the reserved stacks a crash cut off.
type Recovering =
    Recovery<Reconciler<GitCheckout, Compose, Removal, Tracing>, DockerContainers, Tracing>;

/// Takes a stack down and removes its decrypted files.
type Down = DiscardingTeardown<DockerCompose, TmpfsStore>;

/// What the agent removes with: it takes removed stacks down and carries out tombstones.
type Removal =
    Remover<OrphanSweep<DockerProjects, Down>, Purge<Down, ControllerDesk, DockerPurger>>;

const HOST_VAR: &str = "AEGIS_HOST";
const CHECKOUT_VAR: &str = "AEGIS_CHECKOUT";
const STATE_VAR: &str = "AEGIS_STATE";
const CONTROLLER_VAR: &str = "AEGIS_CONTROLLER";
const RESERVED_VAR: &str = "AEGIS_RESERVED";
/// The devices a stack of this host may declare under `[privileges.<service>]` (#178).
const ALLOW_DEVICES_VAR: &str = "AEGIS_ALLOW_DEVICES";
/// The capabilities a stack of this host may declare under `[privileges.<service>]` (#178).
const ALLOW_CAPS_VAR: &str = "AEGIS_ALLOW_CAPS";
/// The container id Docker gives the agent as its hostname, so the agent never takes itself down.
const CONTAINER_VAR: &str = "HOSTNAME";
/// The image the volumes are copied in, which needs `sh`, `tar`, `age`, `stat` and `chown`.
const BACKUP_IMAGE_VAR: &str = "AEGIS_BACKUP_IMAGE";
/// How often the agent probes Docker for stacks changed outside Aegis: a whole number of seconds,
/// and `0` turns the probe off.
const DRIFT_INTERVAL_VAR: &str = "AEGIS_DRIFT_INTERVAL";
/// How often the agent looks for backups that are due.
const BACKUP_TICK: std::time::Duration = std::time::Duration::from_mins(1);

/// What a reconcile handler needs: the reconciler, where to report, and a lock that lets one
/// reconcile at a time touch the checkout.
struct Agent<Run> {
    reconciler: Run,
    controller: ApiClient,
    turn: Arc<Mutex<()>>,
    upkeep: Option<Upkeep>,
}

/// The `POST /v1/reconciliations` route: converge the host to the commit in the body, report to
/// `controller` and answer with the same report. One reconcile runs at a time; the others wait.
pub fn reconcile_routes<Run>(reconciler: Run, controller: ApiClient) -> Router
where
    Run: Reconcile + Send + Sync + 'static,
{
    let agent = Agent {
        reconciler,
        controller,
        turn: Arc::new(Mutex::new(())),
        upkeep: None,
    };
    agent_routes(Arc::new(agent))
}

/// The restore routes of the agent of `host`.
///
/// They list the archives of a volume, serve them encrypted and restore a volume from a plain
/// archive, for a test or an agent wired by hand. They drive the volumes with `docker` and read the
/// stacks through `repository`.
pub fn restore_routes(host: HostName, repository: Repository, docker: DockerBackup) -> Router {
    let turn = Arc::new(Mutex::new(()));
    let restorer = restoring::restorer(host.clone(), repository, docker);
    restoring::routes(restoring::Restore::new(host, restorer, turn))
}

/// The marker routes of an agent that keeps its markers in `markers`: the commits it rolled back,
/// and the way to clear one, for the controller to relay.
pub fn marker_routes(markers: Markers) -> Router {
    marking::routes(markers)
}

fn agent_routes<Run>(agent: Arc<Agent<Run>>) -> Router
where
    Run: Reconcile + Send + Sync + 'static,
{
    Router::new()
        .route(RECONCILIATIONS_PATH, post(reconcile::<Run>))
        .with_state(agent)
}

/// The stack a request limits the reconcile to, when it names one.
fn focus_of(request: &ReconcileRequest) -> Result<Option<StackName>, Refusal> {
    let named = request.stack().map(StackName::new);
    named.transpose().map_err(|error| malformed(&error))
}

/// The checkout could not move to the commit. What git said can name a remote or a path, so it
/// stays out of the body.
fn checkout_failed(_error: &ReconcileError) -> Refusal {
    Refusal::new(
        StatusCode::BAD_GATEWAY,
        ProblemKind::CheckoutFailed,
        &"the checkout could not move to the commit",
    )
}

/// Converge the host in a task of its own, so dropping the handler (a transport that cancels on
/// hang-up, or a timeout layer added later) cannot stop the reconcile half way and skip removing
/// the decrypted files. The HTTP/1 server used today keeps running the handler anyway.
async fn converge<Run>(
    agent: &Arc<Agent<Run>>,
    commit: CommitSha,
    focus: Option<StackName>,
) -> Result<Report, Refusal>
where
    Run: Reconcile + Send + Sync + 'static,
{
    let worker = Arc::clone(agent);
    let span = tracing::info_span!(
        "reconcile",
        commit = %commit,
        stack = focus.as_ref().map(tracing::field::display),
    );
    let task = tokio::spawn(take_turn(worker, commit, focus).instrument(span));
    let done = task.await;
    let done = done.map_err(|_| internal("the reconcile task failed"))?;
    done.map_err(|error| checkout_failed(&error))
}

/// Wait for the turn, then reconcile. A checkout that cannot move to the commit is logged with no
/// detail, and the answer to the controller says only that it could not move.
async fn take_turn<Run>(
    worker: Arc<Agent<Run>>,
    commit: CommitSha,
    focus: Option<StackName>,
) -> Result<Report, ReconcileError>
where
    Run: Reconcile + Send + Sync + 'static,
{
    let _turn = worker.turn.lock().await;
    let done = match focus {
        Some(stack) => worker.reconciler.reconcile_only(commit, stack).await,
        None => worker.reconciler.reconcile(commit).await,
    };
    if done.is_err() {
        tracing::warn!("the checkout could not move to the commit");
    }
    done
}

async fn reconcile<Run>(
    State(agent): State<Arc<Agent<Run>>>,
    sent: Sent<ReconcileRequest>,
) -> Result<Json<StatusReport>, Refusal>
where
    Run: Reconcile + Send + Sync + 'static,
{
    let request = sent.into_inner();
    let commit = CommitSha::new(request.commit()).map_err(|error| malformed(&error))?;
    let focus = focus_of(&request)?;
    let whole = focus.is_none();
    let started = std::time::Instant::now();
    let done = converge(&agent, commit, focus).await?;
    let report = presented(&agent, &done, started).await;
    // Reporting is best effort: the controller also gets the report as the answer. A report of one
    // stack is not pushed, because it would stand for the whole host.
    if whole {
        agent.controller.report_status(&report).await.ok();
    }
    Ok(Json(report))
}

/// The status report of a finished reconcile, with its duration and the backups' standing.
async fn presented<Run: Send + Sync>(
    agent: &Agent<Run>,
    done: &Report,
    started: std::time::Instant,
) -> StatusReport {
    let report = status_report(done).lasting(took_ms(started));
    match &agent.upkeep {
        Some(upkeep) => upkeep.annotate(report).await,
        None => report,
    }
}

/// The milliseconds since `started`, saturating.
fn took_ms(started: std::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The agent's settings, read from its environment.
struct Settings {
    listen: ListenAddress,
    hosting: Hosting,
    disk: Disk,
    reporting: Reporting,
}

/// Where the agent reports to, and how often it probes Docker between reconciles.
struct Reporting {
    controller: BaseUrl,
    drift: Option<std::time::Duration>,
}

/// Where the agent keeps its files: the checkout it deploys from and its markers.
struct Disk {
    checkout: PathBuf,
    markers: Markers,
}

/// Which stacks the agent deploys: its host's, and the reserved ones it opted in to.
struct Hosting {
    host: HostName,
    reserved: ReservedStacks,
    values: HostValues,
    ceiling: Ceiling,
}

pub(super) fn required(name: &'static str) -> Result<String, ServeError> {
    std::env::var(name).map_err(|_| ServeError::Missing(name))
}

/// The controller `AEGIS_CONTROLLER` names. It must be `https` with the controller's full name,
/// since the controller serves TLS only (`http` to a loopback host is allowed, as for any secret).
fn https_controller(value: &str) -> Result<BaseUrl, ServeError> {
    let base = BaseUrl::new(value.trim());
    if !base.is_protected() {
        let cause = ValueError::NotHttps;
        return Err(invalid(CONTROLLER_VAR, &cause));
    }
    Ok(base)
}

pub(super) fn invalid(variable: &'static str, cause: &impl std::fmt::Display) -> ServeError {
    ServeError::Invalid {
        variable,
        cause: cause.to_string(),
    }
}

/// The comma-separated stack names of `AEGIS_RESERVED`; unset or empty means none.
fn reserved_from(variable: Option<&str>) -> Result<ReservedStacks, ServeError> {
    let names = variable.unwrap_or_default().split(',').map(str::trim);
    let present = names.filter(|name| !name.is_empty());
    present
        .map(|name| StackName::new(name).map_err(|error| invalid(RESERVED_VAR, &error)))
        .collect::<Result<Vec<_>, _>>()
        .map(ReservedStacks::new)
}

/// The probe interval of `AEGIS_DRIFT_INTERVAL`: whole seconds, `0` for none; unset means a minute.
fn drift_interval_from(variable: Option<&str>) -> Result<Option<std::time::Duration>, ServeError> {
    let Some(text) = variable.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(Some(DEFAULT_INTERVAL));
    };
    let seconds: u64 = text
        .parse()
        .map_err(|_| invalid(DRIFT_INTERVAL_VAR, &"must be a whole number of seconds"))?;
    let interval = std::time::Duration::from_secs(seconds);
    Ok((!interval.is_zero()).then_some(interval))
}

/// The comma-separated entries of a list variable; unset or empty means none.
fn entries_of(variable: Option<&str>) -> impl Iterator<Item = &str> {
    let each = variable.unwrap_or_default().split(',').map(str::trim);
    each.filter(|entry| !entry.is_empty())
}

/// The host's ceiling from `AEGIS_ALLOW_DEVICES` and `AEGIS_ALLOW_CAPS`; both unset means a stack
/// may declare nothing.
fn ceiling_from(devices: Option<&str>, capabilities: Option<&str>) -> Result<Ceiling, ServeError> {
    let devices = entries_of(devices)
        .map(|entry| Device::new(entry).map_err(|error| invalid(ALLOW_DEVICES_VAR, &error)))
        .collect::<Result<Devices, _>>()?;
    let capabilities = entries_of(capabilities)
        .map(|entry| Capability::new(entry).map_err(|error| invalid(ALLOW_CAPS_VAR, &error)))
        .collect::<Result<Capabilities, _>>()?;
    Ok(Ceiling::new(Grant::new(devices, capabilities)))
}

/// `AEGIS_CHECKOUT`, which the secret paths and Docker bind mounts are built from, so it must be
/// absolute.
fn absolute_checkout(value: &str) -> Result<PathBuf, ServeError> {
    absolute(CHECKOUT_VAR, value)
}

/// `AEGIS_STATE`, the directory that keeps the markers of rolled-back commits.
fn absolute_state(value: &str) -> Result<PathBuf, ServeError> {
    absolute(STATE_VAR, value)
}

fn absolute(variable: &'static str, value: &str) -> Result<PathBuf, ServeError> {
    let path = PathBuf::from(value);
    path.is_absolute()
        .then_some(path)
        .ok_or_else(|| invalid(variable, &"must be an absolute path"))
}

impl Settings {
    /// The checkout the agent deploys from.
    fn checkout(&self) -> &std::path::Path {
        &self.disk.checkout
    }

    fn from_env() -> Result<Self, ServeError> {
        let listen = listen_from(std::env::var(LISTEN_VAR))?;
        let host = HostName::new(required(HOST_VAR)?).map_err(|error| invalid(HOST_VAR, &error))?;
        let checkout = absolute_checkout(&required(CHECKOUT_VAR)?)?;
        let state = absolute_state(&required(STATE_VAR)?)?;
        Ok(Self {
            listen,
            hosting: Hosting {
                host,
                reserved: reserved_from(std::env::var(RESERVED_VAR).ok().as_deref())?,
                values: HostValues::from_environment()
                    .map_err(|error| invalid("AEGIS_HOST_*", &error))?,
                ceiling: ceiling_from(
                    std::env::var(ALLOW_DEVICES_VAR).ok().as_deref(),
                    std::env::var(ALLOW_CAPS_VAR).ok().as_deref(),
                )?,
            },
            disk: Disk {
                checkout,
                markers: Markers::new(state),
            },
            reporting: Reporting {
                controller: https_controller(&required(CONTROLLER_VAR)?)?,
                drift: drift_interval_from(std::env::var(DRIFT_INTERVAL_VAR).ok().as_deref())?,
            },
        })
    }

    fn compose(&self) -> Result<Compose, ServeError> {
        let secrets = SecretPorts::new(SopsDecrypt::default(), TmpfsStore::from_environment());
        let docker =
            DockerCompose::new(self.checkout()).with_host_values(self.hosting.values.clone());
        let decrypting = DecryptingCompose::new(docker, secrets, self.checkout());
        let desk = ControllerDesk::new(ApiClient::new(self.reporting.controller.clone())?);
        let ports = SidecarPorts::new(
            DockerStateProbe::default(),
            desk,
            TmpfsStore::from_environment(),
        );
        let sidecar = SidecarCompose::new(decrypting, ports);
        let rejoining = RejoiningCompose::new(sidecar, DockerRejoin::default());
        let controller = StackName::new(CONTROLLER_STACK)
            .and_then(|name| ProjectName::for_stack(&name))
            .map_err(|error| invalid("controller stack", &error))?;
        let checked = ServiceChecked::new(rejoining, DockerContainers::new(self.checkout()));
        let markers = self.disk.markers.clone();
        let guarded = Guarded::new(controller, markers.clone());
        let rolling =
            RollingBackCompose::new(checked, DockerContainers::new(self.checkout()), guarded);
        let applying = ApplyingCompose::new(rolling, markers.clone(), self.reserved_projects());
        let recording = RecordingCompose::new(applying, self.probe());
        let host = DockerHosting::new(self.checkout()).with_state(markers.state());
        Ok(HandingOffCompose::new(recording, host, markers))
    }

    fn removal(&self) -> Result<Removal, ServeError> {
        let host = self.hosting.host.clone();
        let directory = self.checkout().join("hosts").join(host.as_str());
        let own = std::env::var(CONTAINER_VAR).unwrap_or_default();
        let projects = DockerProjects::new(directory).excluding(&own);
        let desk = ControllerDesk::new(ApiClient::new(self.reporting.controller.clone())?);
        let docker =
            DockerCompose::new(self.checkout()).with_host_values(self.hosting.values.clone());
        let down = DiscardingTeardown::new(docker, TmpfsStore::from_environment());
        let sweep = OrphanSweep::new(host, projects, down.clone());
        let checkout = HostPath::new(self.checkout().to_string_lossy())
            .map_err(|error| invalid(CHECKOUT_VAR, &error))?;
        let protected = HostPaths::new(vec![checkout]);
        let purge = Purge::new(down, desk, DockerPurger::default()).protecting(protected);
        Ok(Remover::new(sweep, purge))
    }

    fn repository(&self) -> Repository {
        Repository::new(
            FsRepo::new(self.checkout()),
            SerdeStackParser::new(self.hosting.values.clone()),
            SopsCheck,
        )
        .with_ceiling(self.hosting.ceiling.clone())
    }

    /// The probe of Docker: containers from the daemon, the hashes the last deploy left from the
    /// state directory.
    fn probe(&self) -> Looking {
        let files = FingerprintFiles::new(self.disk.markers.state());
        Probe::new(DockerCensus::default(), files)
    }

    /// The backup duty: it reads the checkout like the reconciler and keeps archives out of it.
    fn upkeep(&self) -> Result<Upkeep, ServeError> {
        let image = std::env::var(BACKUP_IMAGE_VAR).ok();
        let named = image.filter(|name| !name.trim().is_empty());
        let docker = DockerBackup::default().with_image_from(named);
        let backups = Backups::new(docker, FsVault, SystemCalendar);
        let checkout = HostPath::new(self.checkout().to_string_lossy())
            .map_err(|error| invalid(CHECKOUT_VAR, &error))?;
        let duty = Duty::new(self.hosting.host.clone(), backups, self.repository());
        let watch = Watch::new(self.hosting.host.clone(), self.repository(), self.probe());
        Ok(Upkeep::new(duty.keeping_out_of(checkout)).watching(watch))
    }

    /// The restore routes: they read the checkout like the backup duty and use the same image.
    fn restore(&self, turn: Arc<Mutex<()>>) -> restoring::Restore {
        let image = std::env::var(BACKUP_IMAGE_VAR).ok();
        let named = image.filter(|name| !name.trim().is_empty());
        let docker = DockerBackup::default().with_image_from(named);
        let host = self.hosting.host.clone();
        let restorer = restoring::restorer(host.clone(), self.repository(), docker);
        restoring::Restore::new(host, restorer, turn)
    }

    /// The projects of the reserved stacks the agent opted in to.
    fn reserved_projects(&self) -> Vec<ProjectName> {
        let names = self.hosting.reserved.iter();
        names
            .filter_map(|name| ProjectName::for_stack(name).ok())
            .collect()
    }

    fn reconciler(&self) -> Result<Recovering, ServeError> {
        let repository = self.repository();
        let git = GitCheckout::new(self.checkout());
        let ports = ReconcilePorts::new(git, self.compose()?, repository).with_events(Tracing);
        let reconciler = Reconciler::new(self.hosting.host.clone(), ports);
        let reserved = reconciler.with_reserved(self.hosting.reserved.clone());
        let inner = reserved.with_removal(self.removal()?);
        let docker = DockerContainers::new(self.checkout()).with_markers(self.disk.markers.clone());
        let recovery = Recovery::new(inner, docker, self.hosting.reserved.clone());
        Ok(recovery.with_events(Tracing))
    }
}

/// Serve an agent on `listener`: the health endpoint and the extra `routes`, such as
/// [`reconcile_routes`], behind the tag check that admits only the controller.
///
/// # Errors
///
/// The same as [`super::serve`].
pub async fn serve_agent<Lookup>(
    listener: TcpListener,
    whois: Lookup,
    routes: Router,
) -> Result<(), ServeError>
where
    Lookup: WhoIs + Send + Sync + 'static,
{
    serve_agent_for(listener, whois, routes).await
}

/// [`serve_agent`] on any listener, such as the TLS one of the node's certificate.
///
/// # Errors
///
/// The same as [`super::serve`].
pub async fn serve_agent_for<Serving, Lookup>(
    listener: Serving,
    whois: Lookup,
    routes: Router,
) -> Result<(), ServeError>
where
    Serving: Listener<Addr = SocketAddr>,
    for<'conn> SocketAddr: Connected<IncomingStream<'conn, Serving>>,
    Lookup: WhoIs + Send + Sync + 'static,
{
    serve_routes(
        listener,
        Guard::new(Role::Agent, whois),
        Routes::from(routes),
    )
    .await
}

/// Every [`BACKUP_TICK`], back up the stacks that are due, between reconciles, and push the report
/// again when the standing of a backup changed.
async fn keep_tending<Run>(agent: Arc<Agent<Run>>)
where
    Run: Send + Sync + 'static,
{
    loop {
        tokio::time::sleep(BACKUP_TICK).await;
        tend_once(&agent).await;
    }
}

/// Every `period`, look at the live containers of the stacks of the last reconcile and push the
/// report again when a stack differs from what the commit declares differently than before.
async fn keep_watching<Run>(agent: Arc<Agent<Run>>, period: std::time::Duration)
where
    Run: Send + Sync + 'static,
{
    loop {
        tokio::time::sleep(period).await;
        watch_once(&agent).await;
    }
}

async fn watch_once<Run: Send + Sync>(agent: &Agent<Run>) {
    let Some(upkeep) = &agent.upkeep else {
        return;
    };
    let turn = agent.turn.lock().await;
    let changed = upkeep.look().await;
    drop(turn);
    if let Some(report) = changed {
        agent.controller.report_status(&report).await.ok();
    }
}

async fn tend_once<Run: Send + Sync>(agent: &Agent<Run>) {
    let Some(upkeep) = &agent.upkeep else {
        return;
    };
    let turn = agent.turn.lock().await;
    let changed = upkeep.tend().await;
    drop(turn);
    if let Some(report) = changed {
        agent.controller.report_status(&report).await.ok();
    }
}

/// Say which stale paths the sweep was not allowed to remove: the path only, never its content.
fn warn_of_leftovers(leftovers: &aegis_application::Leftovers) {
    for path in leftovers {
        tracing::warn!(path = %path, "cannot remove a stale decrypted-files directory");
    }
}

/// Reconcile at the commit the checkout is at: that applies again the reserved stacks a crash cut
/// off, every stack an earlier agent left behind, such as one the agent before a handoff rejected,
/// and after a reboot writes the file secrets again. It waits for its turn, so it never overlaps a
/// reconcile.
async fn reconcile_when_started(agent: Arc<Agent<Recovering>>, checkout: PathBuf) {
    startup::announce(agent, StartUp::following(GitCheckout::new(checkout))).await;
}

/// Start the background duties: the reconcile at start-up, the backups and the drift probe.
fn start_duties(agent: &Arc<Agent<Recovering>>, settings: &Settings) {
    if let Some(period) = settings.reporting.drift {
        tokio::spawn(keep_watching(Arc::clone(agent), period));
    }
    tokio::spawn(reconcile_when_started(
        Arc::clone(agent),
        settings.checkout().to_path_buf(),
    ));
    tokio::spawn(keep_tending(Arc::clone(agent)));
}

/// Every route of a full agent: the reconcile, the restores and the markers.
fn routes_of(agent: Arc<Agent<Recovering>>, settings: &Settings) -> Router {
    let restore = settings.restore(Arc::clone(&agent.turn));
    agent_routes(agent)
        .merge(restoring::routes(restore))
        .merge(marking::routes(settings.disk.markers.clone()))
}

/// The agent's listener and the certificate it serves.
struct Secured {
    listener: Served,
    tls: TlsServing,
}

/// Bind `AEGIS_LISTEN` and wrap it in TLS with the node's certificate; the agent does not start
/// without one.
async fn secure(listen: ListenAddress) -> Result<Secured, ServeError> {
    let address = listen.socket();
    let tcp = TcpListener::bind(address)
        .await
        .map_err(|cause| ServeError::Bind { address, cause })?;
    let tls = tls_for().await?;
    let secured = TlsListener::new(tcp, tls.config()?, tls.name()).map_err(ServeError::Serve)?;
    Ok(Secured {
        listener: secured.served(),
        tls,
    })
}

async fn agent_of(settings: &Settings) -> Result<Arc<Agent<Recovering>>, ServeError> {
    let controller = ApiClient::new(settings.reporting.controller.clone())?;
    let swept = TmpfsStore::from_environment().sweep().await;
    let leftovers = swept.map_err(ServeError::Sweep)?;
    warn_of_leftovers(&leftovers);
    Ok(Arc::new(Agent {
        reconciler: settings.reconciler()?,
        controller,
        turn: Arc::new(Mutex::new(())),
        upkeep: Some(settings.upkeep()?),
    }))
}

async fn run(settings: Settings) -> Result<(), ServeError> {
    let Secured { listener, tls } = secure(settings.listen).await?;
    let agent = agent_of(&settings).await?;
    let whois = TailscaleWhois::new()?;
    start_duties(&agent, &settings);
    let routes = routes_of(agent, &settings);
    tokio::select! {
        done = serve_agent_for(listener, whois, routes) => done,
        never = tls.keep_fresh() => match never {},
        lost = tailnet_lost() => Err(lost),
    }
}

/// Fail at start, rather than at the first deploy, when the daemon or Compose cannot be used.
fn require_docker() -> Result<(), ServeError> {
    crate::docker_socket_from_environment()?;
    crate::find_compose_program()?;
    Ok(())
}

/// Run an agent on its own runtime until it fails.
///
/// It listens on `AEGIS_LISTEN`, deploys the stacks of `AEGIS_HOST` from the git checkout at
/// `AEGIS_CHECKOUT`, and reports to the controller at `AEGIS_CONTROLLER`. The reserved `aegis/`
/// stacks named in `AEGIS_RESERVED` (comma-separated, optional) are deployed too.
///
/// # Errors
///
/// Returns a [`ServeError`] when a variable is missing or invalid, the Docker endpoint is not
/// supported or `docker-compose` is not installed, the runtime cannot start, the
/// address cannot be bound, decrypted files left by an earlier run cannot be removed or the server
/// fails.
pub fn serve_agent_from_env() -> Result<(), ServeError> {
    require_docker()?;
    let settings = Settings::from_env()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(ServeError::Runtime)?;
    runtime.block_on(run(settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_stacks_are_a_comma_separated_list() {
        let reserved = reserved_from(Some("controller, agent,")).unwrap();
        let names: Vec<&str> = reserved.iter().map(StackName::as_str).collect();
        assert_eq!(names, ["controller", "agent"]);
    }

    #[test]
    fn the_ceiling_lists_devices_and_capabilities_and_defaults_to_nothing() {
        let ceiling = ceiling_from(Some("/dev/dri:/dev/dri, /dev/kvm,"), Some("sys_nice")).unwrap();
        let wanted = Grant::new(
            Devices::new(vec![Device::new("/dev/dri:/dev/dri").unwrap()]),
            Capabilities::new(vec![Capability::new("SYS_NICE").unwrap()]),
        );
        assert!(ceiling.exceeded_by(&wanted).is_empty());
        let none = ceiling_from(None, Some("")).unwrap();
        assert_eq!(none.exceeded_by(&wanted), wanted);
    }

    #[test]
    fn a_bad_ceiling_entry_names_its_variable() {
        let devices = ceiling_from(Some("dri"), None);
        assert!(matches!(
            devices,
            Err(ServeError::Invalid {
                variable: "AEGIS_ALLOW_DEVICES",
                ..
            })
        ));
        let capabilities = ceiling_from(None, Some("A B"));
        assert!(matches!(
            capabilities,
            Err(ServeError::Invalid {
                variable: "AEGIS_ALLOW_CAPS",
                ..
            })
        ));
    }

    #[test]
    fn no_reserved_stacks_is_the_default() {
        assert!(reserved_from(None).unwrap().is_empty());
        assert!(reserved_from(Some("")).unwrap().is_empty());
    }

    #[test]
    fn the_checkout_must_be_an_absolute_path() {
        assert!(matches!(
            absolute_checkout("relative/repo"),
            Err(ServeError::Invalid { .. })
        ));
        assert_eq!(
            absolute_checkout("/var/lib/aegis/repo").unwrap(),
            PathBuf::from("/var/lib/aegis/repo")
        );
    }

    #[test]
    fn a_bad_reserved_name_is_refused() {
        let result = reserved_from(Some("../etc"));
        assert!(matches!(result, Err(ServeError::Invalid { .. })));
    }
}
