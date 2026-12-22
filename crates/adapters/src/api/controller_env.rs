//! Wires a full controller from its environment.

use std::convert::Infallible;
use std::future::Future;
use std::num::NonZeroU32;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aegis_application::{
    Allowance, BranchName, BumpPorts, Bumper, MintLimits, Poller, Repository, UpdateScan,
};
use aegis_domain::{HostName, Logins, Secret, ValueError};
use tokio::net::TcpListener;

use super::agent::{invalid, required};
use super::controller::{AgentAddress, Hub, Upkeep};
use super::enroll::{EnrollDesks, enroll_desks_from_env};
use super::server::{
    LISTEN_VAR, ListenAddress, Operated, Routes, ServeError, listen_from, serve_controller_for,
    tailnet_lost, tls_for,
};
use super::shell::{Shell, ShellError};
use crate::SecretVariable;
use crate::git::{GitCheckout, Remote};
use crate::http::BaseUrl;
use crate::logging::Tracing;
use crate::sqlite_history::SqliteChronicle;
use crate::tls::{Served, TlsListener, TlsServing};
use crate::{
    FsRepo, GitFollower, GitPublisher, GithubForge, GithubRepo, OciRegistry, SerdeStackParser,
    SopsCheck, TailscaleWhois,
};
use crate::{Remembered, TailscaleStatus};

const REPO_URL_VAR: &str = "AEGIS_REPO_URL";
const REPO_BRANCH_VAR: &str = "AEGIS_REPO_BRANCH";
const WORKDIR_VAR: &str = "AEGIS_WORKDIR";
/// The file of the event history in `AEGIS_STATE_DIR`.
const HISTORY_FILE: &str = "events.db";
const STATE_DIR_VAR: &str = "AEGIS_STATE_DIR";
/// The directory of the dashboard's files, which the controller serves at `/`.
const WEB_DIR_VAR: &str = "AEGIS_WEB_DIR";
const POLL_VAR: &str = "AEGIS_POLL_SECS";
const AGENTS_VAR: &str = "AEGIS_AGENTS";
const OPERATORS_VAR: &str = "AEGIS_OPERATORS";
const MINT_PER_STACK_VAR: &str = "AEGIS_MINT_PER_STACK";
const MINT_PER_HOST_VAR: &str = "AEGIS_MINT_PER_HOST";
const MINT_TOTAL_VAR: &str = "AEGIS_MINT_TOTAL";
const MINT_WINDOW_VAR: &str = "AEGIS_MINT_WINDOW_SECS";
const UPDATE_CHECK_VAR: &str = "AEGIS_UPDATE_CHECK_SECS";
const PUSH_URL_VAR: &str = "AEGIS_PUSH_URL";
const PUSH_WORKDIR_VAR: &str = "AEGIS_PUSH_WORKDIR";
const TOKEN_FILE_VAR: &str = "AEGIS_GITHUB_TOKEN_FILE";
const WEBHOOK_LISTEN_VAR: &str = "AEGIS_WEBHOOK_LISTEN";
const WEBHOOK_SECRET_VAR: &str = "AEGIS_WEBHOOK_SECRET";
const WEBHOOK_SECRET_FILE_VAR: &str = "AEGIS_WEBHOOK_SECRET_FILE";

/// The fewest seconds of the mint window, so the limits cannot be made meaningless.
const MIN_MINT_WINDOW_SECS: u64 = 60;

/// The variables of the controller's own settings that it refuses to start without, besides
/// `AEGIS_LISTEN` and the enrolment variables of [`super::CONTROLLER_REQUIRED`].
pub const REPOSITORY_REQUIRED: [&str; 2] = [REPO_URL_VAR, WORKDIR_VAR];

/// The branch followed when `AEGIS_REPO_BRANCH` is not set.
const DEFAULT_BRANCH: &str = "main";

/// The seconds between two looks at the repository when `AEGIS_POLL_SECS` is not set.
const DEFAULT_POLL_SECS: u64 = 60;

/// The fewest seconds between two looks, so the remote is not hammered.
const MIN_POLL_SECS: u64 = 5;

/// The seconds between two looks at the registries when `AEGIS_UPDATE_CHECK_SECS` is not set.
const DEFAULT_UPDATE_CHECK_SECS: u64 = 6 * 60 * 60;

/// The fewest seconds between two looks at the registries, so they are not hammered.
const MIN_UPDATE_CHECK_SECS: u64 = 60;

/// The controller's settings, read from its environment.
struct Settings {
    serving: Serving,
    remote: Remote,
    folders: Folders,
    watch: Watch,
}

/// The directories of the controller: the disposable checkout, the one place that keeps its
/// event history when there is one, and the dashboard's files when it serves them.
struct Folders {
    work: PathBuf,
    state: Option<PathBuf>,
    web: Option<PathBuf>,
}

/// Where the controller listens and the Tailscale side of the `POST /v1/enrollments` and
/// `DELETE /v1/nodes/{hostname}` routes it serves beside the status.
struct Serving {
    listening: Listening,
    enroll: EnrollDesks,
    update_check: Option<Duration>,
    publishing: Option<Publishing>,
}

/// The tailnet address of the API and, when webhooks are on, the address that takes them.
struct Listening {
    listen: ListenAddress,
    webhook: Option<Hooking>,
}

/// The listener of `POST /v1/webhooks` and the secret that admits a request to it.
struct Hooking {
    listen: ListenAddress,
    secret: Secret,
}

/// Where and how the controller puts newer images into git: the remote it may write, the
/// repository on GitHub, the file of the token that may write it and the scratch clone it works in.
struct Publishing {
    remote: Remote,
    repo: GithubRepo,
    token_file: PathBuf,
    workdir: PathBuf,
}

/// How often to look, which agents to tell, which people may operate the controller and how many
/// keys it mints.
struct Watch {
    interval: Duration,
    agents: Vec<AgentAddress>,
    operators: Logins,
    limits: MintLimits,
}

/// A count of keys from `variable`, or `standard` when it is unset; zero and anything that is no
/// whole number are refused.
fn allowance_from(
    name: &'static str,
    variable: Option<&str>,
    standard: Allowance,
) -> Result<Allowance, ServeError> {
    let Some(text) = variable else {
        return Ok(standard);
    };
    let count: NonZeroU32 = text.trim().parse().map_err(|error| invalid(name, &error))?;
    Ok(Allowance::new(count))
}

/// The key limits of the environment: `AEGIS_MINT_PER_STACK`, `AEGIS_MINT_PER_HOST`,
/// `AEGIS_MINT_TOTAL` and `AEGIS_MINT_WINDOW_SECS`, each defaulting to the standard limits.
fn limits_from_env() -> Result<MintLimits, ServeError> {
    let standard = MintLimits::standard();
    let read = |name: &'static str| std::env::var(name).ok();
    let per_stack = allowance_from(
        MINT_PER_STACK_VAR,
        read(MINT_PER_STACK_VAR).as_deref(),
        standard.per_stack(),
    )?;
    let per_host = allowance_from(
        MINT_PER_HOST_VAR,
        read(MINT_PER_HOST_VAR).as_deref(),
        standard.per_host(),
    )?;
    let total = allowance_from(
        MINT_TOTAL_VAR,
        read(MINT_TOTAL_VAR).as_deref(),
        standard.total(),
    )?;
    let window = window_from(read(MINT_WINDOW_VAR).as_deref(), standard.window())?;
    Ok(MintLimits::new(per_stack, per_host, total).over(window))
}

/// `AEGIS_MINT_WINDOW_SECS`, or `standard`; shorter than the minimum is refused.
fn window_from(variable: Option<&str>, standard: Duration) -> Result<Duration, ServeError> {
    let Some(text) = variable else {
        return Ok(standard);
    };
    let seconds: u64 = text
        .trim()
        .parse()
        .map_err(|error| invalid(MINT_WINDOW_VAR, &error))?;
    if seconds < MIN_MINT_WINDOW_SECS {
        return Err(invalid(MINT_WINDOW_VAR, &"must be at least 60 seconds"));
    }
    Ok(Duration::from_secs(seconds))
}

/// The logins of `AEGIS_OPERATORS`, comma-separated; unset or empty means nobody, so no operator
/// is admitted.
fn operators_from(variable: Option<&str>) -> Result<Logins, ServeError> {
    Logins::parse_list(variable.unwrap_or_default()).map_err(|error| invalid(OPERATORS_VAR, &error))
}

/// The `host=url` pairs of `AEGIS_AGENTS`, comma-separated; unset or empty means none.
fn agents_from(variable: Option<&str>) -> Result<Vec<AgentAddress>, ServeError> {
    let entries = variable.unwrap_or_default().split(',').map(str::trim);
    let present = entries.filter(|entry| !entry.is_empty());
    present.map(agent_from).collect()
}

fn agent_from(entry: &str) -> Result<AgentAddress, ServeError> {
    let (name, url) = entry
        .split_once('=')
        .ok_or_else(|| invalid(AGENTS_VAR, &"entries are host=url"))?;
    let host = HostName::new(name.trim()).map_err(|error| invalid(AGENTS_VAR, &error))?;
    let carries_credentials = url.contains('@');
    carries_credentials.then_some(()).map_or(Ok(()), |()| {
        Err(invalid(AGENTS_VAR, &"URLs carry no credentials"))
    })?;
    let base = BaseUrl::new(url.trim());
    if !base.is_protected() {
        return Err(invalid(AGENTS_VAR, &ValueError::AgentNotHttps));
    }
    Ok(AgentAddress::new(host, base))
}

/// `AEGIS_POLL_SECS`, or the default; shorter than the minimum is refused.
fn interval_from(variable: Option<&str>) -> Result<Duration, ServeError> {
    let seconds = match variable {
        None => DEFAULT_POLL_SECS,
        Some(text) => text
            .trim()
            .parse()
            .map_err(|error| invalid(POLL_VAR, &error))?,
    };
    if seconds < MIN_POLL_SECS {
        return Err(invalid(POLL_VAR, &"must be at least 5 seconds"));
    }
    Ok(Duration::from_secs(seconds))
}

/// `AEGIS_UPDATE_CHECK_SECS`: the seconds between two looks at the registries, `0` for never, the
/// default when unset; anything between 1 and 59 is refused.
fn update_check_from(variable: Option<&str>) -> Result<Option<Duration>, ServeError> {
    let seconds = match variable {
        None => DEFAULT_UPDATE_CHECK_SECS,
        Some(text) => text
            .trim()
            .parse()
            .map_err(|error| invalid(UPDATE_CHECK_VAR, &error))?,
    };
    if seconds == 0 {
        return Ok(None);
    }
    if seconds < MIN_UPDATE_CHECK_SECS {
        return Err(invalid(
            UPDATE_CHECK_VAR,
            &"must be 0 or at least 60 seconds",
        ));
    }
    Ok(Some(Duration::from_secs(seconds)))
}

/// `AEGIS_WORKDIR`, which is wiped and rebuilt as needed, so it must be absolute.
fn workdir_from(value: &str) -> Result<PathBuf, ServeError> {
    let path = PathBuf::from(value);
    let climbs = path.components().any(|part| part == Component::ParentDir);
    let usable = path.is_absolute() && path.parent().is_some() && !climbs;
    usable.then_some(path).ok_or_else(|| {
        invalid(
            WORKDIR_VAR,
            &"must be an absolute path below the root, without ..",
        )
    })
}

/// `AEGIS_STATE_DIR`, where the event history is kept: unset or empty keeps it in memory, otherwise
/// it must be an absolute path without `..`.
fn state_from(variable: Option<&str>) -> Result<Option<PathBuf>, ServeError> {
    let Some(value) = variable.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let path = PathBuf::from(value);
    let climbs = path.components().any(|part| part == Component::ParentDir);
    let usable = path.is_absolute() && !climbs;
    let wrong = || invalid(STATE_DIR_VAR, &"must be an absolute path without ..");
    usable.then_some(Some(path)).ok_or_else(wrong)
}

/// The history of events: `events.db` in the state directory, or memory without one.
async fn history_in(state: Option<&Path>) -> Result<SqliteChronicle, ServeError> {
    if let Some(directory) = state {
        let made = tokio::fs::create_dir_all(directory).await;
        made.map_err(|error| invalid(STATE_DIR_VAR, &error))?;
    }
    let opened = match state {
        Some(directory) => SqliteChronicle::in_file(&directory.join(HISTORY_FILE)).await,
        None => SqliteChronicle::in_memory().await,
    };
    opened.map_err(|error| invalid(STATE_DIR_VAR, &error))
}

fn serving_from_env(listen: ListenAddress, branch: &str) -> Result<Serving, ServeError> {
    Ok(Serving {
        listening: Listening {
            listen,
            webhook: hooking_from_env()?,
        },
        enroll: enroll_desks_from_env()?,
        update_check: update_check_from(std::env::var(UPDATE_CHECK_VAR).ok().as_deref())?,
        publishing: publishing_from_env(branch)?,
    })
}

fn folders_from_env() -> Result<Folders, ServeError> {
    Ok(Folders {
        work: workdir_from(&required(WORKDIR_VAR)?)?,
        state: state_from(std::env::var(STATE_DIR_VAR).ok().as_deref())?,
        web: web_from(std::env::var(WEB_DIR_VAR).ok().as_deref()),
    })
}

/// `AEGIS_WEB_DIR`, the dashboard's files: unset or empty serves no dashboard. Any other value is
/// kept as it is, and one that cannot be served turns the dashboard off at start rather than
/// stopping the controller (see [`shell_in`]).
fn web_from(variable: Option<&str>) -> Option<PathBuf> {
    variable
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The dashboard shell in `web`, or none when it is off. A directory that cannot be served turns
/// the dashboard off with one warning that names its closed kind, never the path or what it holds:
/// a fault of the dashboard never stops the reconciles.
async fn shell_in(web: Option<&Path>) -> Option<Shell> {
    let loaded = Shell::load(web?).await;
    let warn = |error: &ShellError| {
        tracing::warn!(
            kind = error.kind(),
            "the dashboard is off: {WEB_DIR_VAR} is unusable"
        );
    };
    loaded.inspect_err(warn).ok()
}

/// The `routes`, with the dashboard `shell` when there is one.
fn with_shell(routes: Routes, shell: Option<Shell>) -> Routes {
    match shell {
        Some(shell) => routes.shell(shell),
        None => routes,
    }
}

impl Settings {
    fn from_env() -> Result<Self, ServeError> {
        let listen = listen_from(std::env::var(LISTEN_VAR))?;
        let branch = std::env::var(REPO_BRANCH_VAR).unwrap_or_else(|_| DEFAULT_BRANCH.to_owned());
        let remote = Remote::new(&required(REPO_URL_VAR)?, &branch)
            .map_err(|error| invalid(REPO_URL_VAR, &error))?;
        let watch = Watch {
            interval: interval_from(std::env::var(POLL_VAR).ok().as_deref())?,
            agents: agents_from(std::env::var(AGENTS_VAR).ok().as_deref())?,
            operators: operators_from(std::env::var(OPERATORS_VAR).ok().as_deref())?,
            limits: limits_from_env()?,
        };
        Ok(Self {
            serving: serving_from_env(listen, &branch)?,
            remote,
            folders: folders_from_env()?,
            watch,
        })
    }

    /// The work directories, each replaced by its subdirectory when another uid owns it.
    async fn below_foreign_owners(mut self) -> Self {
        self.folders.work = GitCheckout::work_below_foreign_owner(self.folders.work).await;
        self.serving.publishing = below_foreign_owner(self.serving.publishing).await;
        self
    }

    async fn looking(&self) -> Result<Looking, ServeError> {
        let scan = UpdateScan::new(OciRegistry::new()?);
        match &self.serving.publishing {
            Some(publishing) => bumping(publishing, self.remote.branch(), scan).await,
            None => Ok(Looking::Only(scan)),
        }
    }

    fn poller(&self) -> Arc<Poller<GitFollower, Tracing>> {
        let git = GitFollower::new(&self.folders.work, self.remote.clone());
        let repository = Repository::new(
            FsRepo::new(&self.folders.work),
            SerdeStackParser::offline(),
            SopsCheck,
        );
        Arc::new(Poller::new(git, repository).with_events(Tracing))
    }
}

async fn below_foreign_owner(publishing: Option<Publishing>) -> Option<Publishing> {
    let mut publishing = publishing?;
    let workdir = std::mem::take(&mut publishing.workdir);
    publishing.workdir = GitCheckout::work_below_foreign_owner(workdir).await;
    Some(publishing)
}

/// Detection that also puts newer images into pull requests against `branch`.
async fn bumping(
    publishing: &Publishing,
    branch: &str,
    scan: UpdateScan<OciRegistry>,
) -> Result<Looking, ServeError> {
    let publisher = GitPublisher::new(&publishing.workdir, publishing.remote.clone());
    let token = token_from(&publishing.token_file).await?;
    let forge = GithubForge::new(publishing.repo.clone(), token)?;
    let ports = BumpPorts::new(OciRegistry::new()?, publisher, forge);
    let bumper = Bumper::new(ports, BranchName::new(branch));
    Ok(Looking::Bumping(Box::new(Upkeep::new(scan, bumper))))
}

/// What looks at the registries: detection only, or detection that also puts newer images into
/// git.
enum Looking {
    Only(UpdateScan<OciRegistry>),
    Bumping(Box<Upkeep<OciRegistry, GitPublisher, GithubForge>>),
}

impl Looking {
    /// Look at the registries every `interval`, or never when there is none.
    async fn watch(&self, hub: &Hub, interval: Option<Duration>) -> Infallible {
        match (self, interval) {
            (_, None) => std::future::pending().await,
            (Self::Only(scan), Some(every)) => hub.watch_updates(scan, every).await,
            (Self::Bumping(upkeep), Some(every)) => hub.watch_bumping(upkeep, every).await,
        }
    }
}

/// The three `AEGIS_PUSH_*` and `AEGIS_GITHUB_TOKEN_FILE` variables, which are set all together or
/// not at all: without them the controller only detects newer images.
fn publishing_from_env(branch: &str) -> Result<Option<Publishing>, ServeError> {
    let read = |name: &'static str| std::env::var(name).ok();
    let url = read(PUSH_URL_VAR);
    let workdir = read(PUSH_WORKDIR_VAR);
    let token = read(TOKEN_FILE_VAR);
    if url.is_none() && workdir.is_none() && token.is_none() {
        return Ok(None);
    }
    let missing =
        |name: &'static str| invalid(name, &"must be set together with the other push variables");
    let url = url.ok_or_else(|| missing(PUSH_URL_VAR))?;
    let workdir = workdir.ok_or_else(|| missing(PUSH_WORKDIR_VAR))?;
    let token = token.ok_or_else(|| missing(TOKEN_FILE_VAR))?;
    let remote = Remote::new(&url, branch).map_err(|error| invalid(PUSH_URL_VAR, &error))?;
    let repo = GithubRepo::from_url(&url).map_err(|error| invalid(PUSH_URL_VAR, &error))?;
    Ok(Some(Publishing {
        remote,
        repo,
        token_file: token_path_from(&token)?,
        workdir: push_workdir_from(&workdir)?,
    }))
}

/// `AEGIS_PUSH_WORKDIR`, which is wiped and rebuilt as needed, so it must be absolute.
fn push_workdir_from(value: &str) -> Result<PathBuf, ServeError> {
    workdir_from(value).map_err(|_| {
        invalid(
            PUSH_WORKDIR_VAR,
            &"must be an absolute path below the root, without ..",
        )
    })
}

/// `AEGIS_GITHUB_TOKEN_FILE`, which must be an absolute path.
fn token_path_from(value: &str) -> Result<PathBuf, ServeError> {
    let file = PathBuf::from(value);
    file.is_absolute()
        .then_some(file)
        .ok_or_else(|| invalid(TOKEN_FILE_VAR, &"must be an absolute path"))
}

/// The token in `file`, without surrounding whitespace.
async fn token_from(file: &Path) -> Result<Secret, ServeError> {
    let text = tokio::fs::read_to_string(file)
        .await
        .map_err(|error| invalid(TOKEN_FILE_VAR, &error.kind()))?;
    let token = text.trim();
    let usable = !token.is_empty();
    usable
        .then(|| Secret::new(token))
        .ok_or_else(|| invalid(TOKEN_FILE_VAR, &"the file is empty"))
}

/// What a loop that never ends answers when it ends anyway: nothing, as it cannot.
const fn never_returns(never: Infallible) -> Result<(), ServeError> {
    match never {}
}

/// `AEGIS_WEBHOOK_LISTEN` with the secret of `AEGIS_WEBHOOK_SECRET` or its `_FILE` variable, which
/// are set together or not at all: without them the controller takes no webhook.
fn hooking_from_env() -> Result<Option<Hooking>, ServeError> {
    let secret = SecretVariable::new(WEBHOOK_SECRET_VAR, WEBHOOK_SECRET_FILE_VAR);
    let named = [
        WEBHOOK_LISTEN_VAR,
        WEBHOOK_SECRET_VAR,
        WEBHOOK_SECRET_FILE_VAR,
    ];
    if named.iter().all(|name| std::env::var_os(name).is_none()) {
        return Ok(None);
    }
    let listen = listen_from(std::env::var(WEBHOOK_LISTEN_VAR)).map_err(|_| {
        invalid(
            WEBHOOK_LISTEN_VAR,
            &"must be set to a socket address with the secret",
        )
    })?;
    let secret = Secret::new(secret.in_environment()?);
    Ok(Some(Hooking { listen, secret }))
}

/// The bound webhook listener and the secret that admits a request to it.
struct Heard {
    listener: TcpListener,
    secret: Secret,
}

/// The listener of the API, the certificate it serves and the dashboard it serves beside the API.
struct Secured {
    listener: Served,
    tls: TlsServing,
    shell: Option<Shell>,
}

/// What the controller needs before it serves: the sockets and what looks at the registries.
struct Ready {
    secured: Secured,
    heard: Option<Heard>,
    looking: Looking,
    hub: Hub,
}

async fn prepare(settings: &Settings) -> Result<Ready, ServeError> {
    let tcp = bind(settings.serving.listening.listen).await?;
    let tls = tls_for().await?;
    let config = tls.config()?;
    let listener = TlsListener::new(tcp, config, tls.name()).map_err(ServeError::Serve)?;
    let heard = match &settings.serving.listening.webhook {
        Some(hooking) => Some(Heard {
            listener: bind(hooking.listen).await?,
            secret: hooking.secret.clone(),
        }),
        None => None,
    };
    let looking = settings.looking().await?;
    let hub = hub_for(settings).await?;
    Ok(Ready {
        secured: Secured {
            listener: listener.served(),
            tls,
            shell: shell_in(settings.folders.web.as_deref()).await,
        },
        heard,
        looking,
        hub,
    })
}

async fn bind(listen: ListenAddress) -> Result<TcpListener, ServeError> {
    let address = listen.socket();
    let listener = TcpListener::bind(address).await;
    listener.map_err(|cause| ServeError::Bind { address, cause })
}

/// Serve the webhook route on its listener, or never when webhooks are off.
async fn hear(hub: &Hub, heard: Option<Heard>, branch: &str) -> Result<(), ServeError> {
    let Some(Heard { listener, secret }) = heard else {
        return std::future::pending().await;
    };
    let routes = hub.webhook_routes(secret, branch);
    axum::serve(listener, routes)
        .await
        .map_err(ServeError::Serve)
}

/// The registry checks and the certificate renewals, which never end.
async fn checking_and_renewing(
    checks: impl Future<Output = Infallible>,
    tls: &TlsServing,
) -> Infallible {
    tokio::select! {
        never = checks => never,
        never = tls.keep_fresh() => never,
    }
}

/// The registry checks and the webhook listener, which run until one of them fails.
async fn beside(
    checks: impl Future<Output = Infallible>,
    hears: impl Future<Output = Result<(), ServeError>>,
) -> Result<(), ServeError> {
    tokio::select! {
        never = checks => never_returns(never),
        done = hears => done,
    }
}

async fn run(settings: Settings) -> Result<(), ServeError> {
    Box::pin(serve(settings.below_foreign_owners().await)).await
}

/// The hub of the agents of `settings`, with the event history opened where they say.
async fn hub_for(settings: &Settings) -> Result<Hub, ServeError> {
    let hub = Hub::limited(&settings.watch.agents, settings.watch.limits)?;
    hub.keep_history(history_in(settings.folders.state.as_deref()).await?);
    Ok(hub)
}

/// Every route of the controller, grouped by who may call it.
fn routes_for(desks: EnrollDesks, hub: &Hub, poller: &Arc<Poller<GitFollower, Tracing>>) -> Routes {
    let enroll = desks.routes(&hub.binding());
    hub.grouped(enroll, Arc::clone(poller))
}

/// Let the hub read the approvals and the tailnet name with the Tailscale client of `desks`.
fn read_tailscale(hub: &Hub, desks: &EnrollDesks) {
    hub.read_approvals(desks.approvals());
    hub.read_tailnet(desks.tailnet_reader());
    hub.retag_with(desks.tagging());
}

/// Who may call the controller as an operator, and the names an operator must dial it by.
fn operated(settings: &Settings) -> Operated<TailscaleWhois> {
    let names = Remembered::new(TailscaleStatus::new());
    Operated::new(
        TailscaleWhois::new(),
        settings.watch.operators.clone(),
        names,
    )
}

async fn serve(settings: Settings) -> Result<(), ServeError> {
    let Ready {
        secured,
        heard,
        looking,
        hub,
    } = prepare(&settings).await?;
    let poller = settings.poller();
    read_tailscale(&hub, &settings.serving.enroll);
    let operated = operated(&settings);
    let routes = with_shell(
        routes_for(settings.serving.enroll, &hub, &poller),
        secured.shell,
    );
    let served = serve_controller_for(secured.listener, operated, routes);
    let checks = looking.watch(&hub, settings.serving.update_check);
    let checks = checking_and_renewing(checks, &secured.tls);
    let beside = beside(checks, hear(&hub, heard, settings.remote.branch()));
    tokio::select! {
        done = served => done,
        never = hub.run(&poller, settings.watch.interval) => never_returns(never),
        done = beside => done,
        lost = tailnet_lost() => Err(lost),
    }
}

/// Run a controller on its own runtime until it fails.
///
/// It listens on `AEGIS_LISTEN`, follows the `AEGIS_REPO_BRANCH` (default `main`) of the
/// repository at `AEGIS_REPO_URL` in the disposable checkout `AEGIS_WORKDIR`, looks every
/// `AEGIS_POLL_SECS` (default 60, at least 5) and tells the agents of `AEGIS_AGENTS`
/// (`host=url`, comma-separated) to converge. It also serves `POST /v1/enrollments`, which needs
/// the Tailscale variables of `AEGIS_TS_CLIENT_ID`, `AEGIS_TS_CLIENT_SECRET` and
/// `AEGIS_ENROLL_TAGS`. Git authenticates with what it inherits: a deploy
/// key through the SSH agent or a credential helper; a URL that carries credentials is refused.
///
/// # Errors
///
/// Returns a [`ServeError`] when a variable is missing or invalid, the runtime cannot start, the
/// address cannot be bound or the server fails.
pub fn serve_controller_from_env() -> Result<(), ServeError> {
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

    fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(future)
    }

    #[test]
    fn an_unset_or_empty_web_directory_serves_no_dashboard() {
        assert_eq!(web_from(None), None);
        assert_eq!(web_from(Some("")), None);
        assert_eq!(
            web_from(Some("/usr/share/aegis/web")),
            Some(PathBuf::from("/usr/share/aegis/web"))
        );
    }

    #[test]
    fn an_unusable_web_directory_turns_the_dashboard_off_instead_of_stopping() {
        let relative = web_from(Some("web/dist"));
        assert!(block_on(shell_in(relative.as_deref())).is_none());
        let missing = Path::new("/nonexistent/aegis-web");
        assert!(block_on(shell_in(Some(missing))).is_none());
        assert!(block_on(shell_in(None)).is_none());
    }

    #[test]
    fn the_poll_interval_defaults_to_a_minute_and_has_a_floor() {
        assert_eq!(interval_from(None).unwrap(), Duration::from_secs(60));
        assert_eq!(interval_from(Some("30")).unwrap(), Duration::from_secs(30));
        assert_eq!(interval_from(Some("5")).unwrap(), Duration::from_secs(5));
        assert!(matches!(
            interval_from(Some("4")),
            Err(ServeError::Invalid { .. })
        ));
        assert!(matches!(
            interval_from(Some("soon")),
            Err(ServeError::Invalid { .. })
        ));
    }

    #[test]
    fn the_update_check_defaults_to_six_hours_and_zero_turns_it_off() {
        assert_eq!(
            update_check_from(None).unwrap(),
            Some(Duration::from_hours(6))
        );
        assert_eq!(update_check_from(Some("0")).unwrap(), None);
        let minute = update_check_from(Some("60")).unwrap();
        assert_eq!(minute, Some(Duration::from_mins(1)));
        assert!(update_check_from(Some("59")).is_err());
        assert!(update_check_from(Some("daily")).is_err());
    }

    #[test]
    fn the_state_directory_is_optional_and_must_be_absolute() {
        assert_eq!(state_from(None).unwrap(), None);
        assert_eq!(state_from(Some("")).unwrap(), None);
        let kept = state_from(Some("/var/lib/aegis-controller")).unwrap();
        assert_eq!(kept, Some(PathBuf::from("/var/lib/aegis-controller")));
        assert!(state_from(Some("state")).is_err());
        assert!(state_from(Some("/var/../etc")).is_err());
    }

    #[test]
    fn a_zero_or_empty_poll_interval_is_refused() {
        assert!(interval_from(Some("0")).is_err());
        assert!(interval_from(Some("")).is_err());
    }

    #[test]
    fn an_agent_url_with_an_at_sign_anywhere_is_refused() {
        assert!(agents_from(Some("a=http://user:pw@h")).is_err());
        assert!(agents_from(Some("a=http://token@h")).is_err());
        assert!(agents_from(Some("a=http://h/path@x")).is_err());
    }

    #[test]
    fn agents_are_comma_separated_host_url_pairs() {
        let agents = agents_from(Some(
            "a=https://a.tail1234.ts.net:7480, b=http://127.0.0.1:7480,",
        ))
        .unwrap();
        assert_eq!(agents.len(), 2);
        assert_eq!(agents_from(None).unwrap(), []);
        assert!(matches!(
            agents_from(Some("a")),
            Err(ServeError::Invalid { .. })
        ));
        assert!(matches!(
            agents_from(Some("../x=http://h")),
            Err(ServeError::Invalid { .. })
        ));
    }

    #[test]
    fn a_plain_http_agent_is_refused_unless_it_is_on_loopback() {
        let refused = agents_from(Some("a=http://100.64.0.1:7480"));
        assert!(matches!(
            refused,
            Err(ServeError::Invalid {
                variable: "AEGIS_AGENTS",
                ..
            })
        ));
        assert!(agents_from(Some("a=http://localhost:7480")).is_ok());
    }

    #[test]
    fn operators_are_comma_separated_logins_and_nobody_by_default() {
        assert!(operators_from(None).unwrap().is_empty());
        assert!(operators_from(Some(" , ")).unwrap().is_empty());
        let listed = operators_from(Some("Ada@Example.com, bob@example.com")).unwrap();
        assert_eq!(listed.len(), 2);
        assert!(matches!(
            operators_from(Some("ada lovelace")),
            Err(ServeError::Invalid { .. })
        ));
    }

    #[test]
    fn the_work_directory_must_be_absolute() {
        assert!(workdir_from("relative").is_err());
        assert!(workdir_from("/").is_err());
        assert!(workdir_from("/var/../etc").is_err());
        assert!(workdir_from("/var/lib/..").is_err());
        assert!(workdir_from("/var/lib/aegis/work").is_ok());
    }

    #[test]
    fn a_mint_allowance_defaults_and_refuses_zero_and_words() {
        let standard = MintLimits::standard().total();
        let unset = allowance_from(MINT_TOTAL_VAR, None, standard).unwrap();
        assert_eq!(unset, standard);
        let set = allowance_from(MINT_TOTAL_VAR, Some(" 7 "), standard).unwrap();
        assert_ne!(set, standard);
        assert!(allowance_from(MINT_TOTAL_VAR, Some("0"), standard).is_err());
        assert!(allowance_from(MINT_TOTAL_VAR, Some("many"), standard).is_err());
    }

    #[test]
    fn the_mint_window_has_a_floor() {
        let standard = Duration::from_hours(1);
        assert_eq!(window_from(None, standard).unwrap(), standard);
        let minute = window_from(Some("60"), standard).unwrap();
        assert_eq!(minute, Duration::from_mins(1));
        assert!(window_from(Some("59"), standard).is_err());
        assert!(window_from(Some("soon"), standard).is_err());
    }
}
