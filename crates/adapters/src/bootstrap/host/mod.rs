//! The host's own files for bootstrap: the age key made by `age-keygen`, the read-only git
//! checkout and the stack files below the bootstrap directory.

use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_application::{
    AgeRecipient, BootstrapError, Execute, Existing, FileText, HostFiles, HostKey, ProcessRequest,
    Program, RUNTIME_DIRECTORY, Reason, RenderHost, RenderedFile, RepoUrl, STATE_ROOT,
    Surroundings, Written,
};
use aegis_domain::{HostPath, ImagePins, RepoPath};
use tokio::io::AsyncWriteExt;

use crate::cli;
use crate::tokio_runtime::TokioRunner;

mod account;

/// How long `age-keygen` may take.
const AGE_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a clone or a fetch may take.
const GIT_TIMEOUT: Duration = Duration::from_mins(10);

/// The environment `age-keygen` inherits, and nothing else.
const AGE_INHERITED: [&str; 2] = ["PATH", "HOME"];

/// Where the files of a bootstrap live on the host.
#[derive(Debug, Clone)]
pub struct Layout {
    checkout: PathBuf,
    stacks: PathBuf,
    key: PathBuf,
    extra: Extra,
}

/// The places beyond the three every bootstrap writes.
#[derive(Debug, Clone)]
struct Extra {
    agent_state: PathBuf,
    ssh: Option<PathBuf>,
    legacy_key: Option<PathBuf>,
    system: System,
}

/// The parts of the host's own system bootstrap reads or configures.
#[derive(Debug, Clone)]
struct System {
    state: PathBuf,
    tmpfiles: PathBuf,
    socket: PathBuf,
    runtime: PathBuf,
}

impl System {
    fn host() -> Self {
        Self {
            state: PathBuf::from(STATE_ROOT),
            tmpfiles: PathBuf::from("/etc/tmpfiles.d/aegis.conf"),
            socket: PathBuf::from("/var/run/docker.sock"),
            runtime: PathBuf::from(RUNTIME_DIRECTORY),
        }
    }
}

impl Layout {
    /// The checkout at `checkout`, the stacks rendered below `stacks` and the age key at `key`.
    #[must_use]
    pub fn new(checkout: PathBuf, stacks: PathBuf, key: PathBuf) -> Self {
        let extra = Extra {
            agent_state: PathBuf::from(STATE_ROOT).join("state"),
            ssh: None,
            legacy_key: None,
            system: System::host(),
        };
        Self {
            checkout,
            stacks,
            key,
            extra,
        }
    }

    /// The same layout whose agent keeps its rollback markers in `directory`, which is created and
    /// handed to the `aegis` user.
    #[must_use]
    pub fn with_agent_state(mut self, directory: PathBuf) -> Self {
        self.extra.agent_state = directory;
        self
    }

    /// The same layout whose ssh key directory, mounted in the containers, is `directory`.
    #[must_use]
    pub fn with_ssh_key_dir(mut self, directory: PathBuf) -> Self {
        self.extra.ssh = Some(directory);
        self
    }

    /// The same layout that offers the age key at `key`, where an earlier install made it, to the
    /// user when there is none at the new place yet.
    #[must_use]
    pub fn with_legacy_key(mut self, key: PathBuf) -> Self {
        self.extra.legacy_key = Some(key);
        self
    }

    /// The same layout whose state directory (`/var/lib/aegis`) is `state`, which tests use.
    #[must_use]
    pub fn with_state(mut self, state: PathBuf) -> Self {
        self.extra.agent_state = state.join("state");
        self.extra.system.state = state;
        self
    }

    /// The same layout whose tmpfiles.d file is `file`, which tests use.
    #[must_use]
    pub fn with_tmpfiles(mut self, file: PathBuf) -> Self {
        self.extra.system.tmpfiles = file;
        self
    }

    /// The same layout whose Docker socket is `socket`, which tests use.
    #[must_use]
    pub fn with_socket(mut self, socket: PathBuf) -> Self {
        self.extra.system.socket = socket;
        self
    }

    /// The same layout whose runtime directory of the agent (`/run/aegis-agent`) is `directory`,
    /// which tests use.
    #[must_use]
    pub fn with_runtime(mut self, directory: PathBuf) -> Self {
        self.extra.system.runtime = directory;
        self
    }

    /// The age key of the `aegis` user, in its home below the state directory.
    #[must_use]
    pub fn default_key() -> PathBuf {
        let home = PathBuf::from(STATE_ROOT).join("home");
        home.join(".config")
            .join("sops")
            .join("age")
            .join("keys.txt")
    }

    /// The age key file `sops` read by default for the user that ran bootstrap before it moved
    /// to the `aegis` user: `$XDG_CONFIG_HOME/sops/age/keys.txt`, else
    /// `$HOME/.config/sops/age/keys.txt`.
    #[must_use]
    pub fn invoker_key() -> Option<PathBuf> {
        let configured = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let home = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"));
        let base = configured.filter(|base| base.is_absolute()).or(home);
        let base = base.filter(|base| base.is_absolute())?;
        Some(base.join("sops").join("age").join("keys.txt"))
    }
}

/// Bootstrap's view of the local machine.
#[derive(Debug, Clone)]
pub struct LocalHost<Run = TokioRunner> {
    layout: Layout,
    runner: Run,
}

impl LocalHost {
    /// The host laid out as `layout`.
    #[must_use]
    pub fn new(layout: Layout) -> Self {
        Self::with_runner(layout, TokioRunner::default())
    }
}

impl<Run> LocalHost<Run> {
    /// The runner of the programs this host runs.
    #[must_use]
    pub const fn runner(&self) -> &Run {
        &self.runner
    }

    /// The host laid out as `layout`, running its programs with `runner`.
    #[must_use]
    pub const fn with_runner(layout: Layout, runner: Run) -> Self {
        Self { layout, runner }
    }
}

fn age_request(arguments: &[&str]) -> ProcessRequest {
    let request = ProcessRequest::new(
        Program::new("age-keygen"),
        Surroundings::only(&AGE_INHERITED),
    );
    request.arguments(arguments.iter().copied())
}

async fn private_directory(path: &Path) -> Result<(), Reason> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let created = tokio::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .await;
    created.map_err(|failure| Reason::new(&failure.kind()))
}

async fn exists(path: &Path) -> Result<bool, Reason> {
    let found = tokio::fs::try_exists(path).await;
    found.map_err(|failure| Reason::new(&failure.kind()))
}

/// Generate the age key at `path` unless a key is already there.
async fn generate<Run: Execute>(runner: &Run, path: &Path) -> Result<(), Reason> {
    if exists(path).await? {
        return Ok(());
    }
    private_directory(path).await?;
    let request = age_request(&["-o", &path.to_string_lossy()]);
    let output = runner.execute(&request, AGE_TIMEOUT).await?;
    cli::succeeded(&output, "age-keygen")
}

/// The recipient of the key at `path`, printed by `age-keygen -y`.
async fn recipient_of<Run: Execute>(runner: &Run, path: &Path) -> Result<AgeRecipient, Reason> {
    let request = age_request(&["-y", &path.to_string_lossy()]);
    let output = runner.execute(&request, AGE_TIMEOUT).await?;
    cli::succeeded(&output, "age-keygen")?;
    let printed = String::from_utf8_lossy(output.stdout());
    AgeRecipient::new(printed.trim()).map_err(|failure| Reason::new(&failure))
}

fn git_request() -> ProcessRequest {
    let request = ProcessRequest::new(Program::new("git"), Surroundings::only(&cli::GIT_INHERITED));
    request
        .arguments(["-c", "protocol.ext.allow=never"])
        .variable("GIT_TERMINAL_PROMPT", "0")
}

fn clone_request(repo: &RepoUrl, directory: &Path) -> ProcessRequest {
    let request = git_request().arguments(["clone", "--quiet", "--"]);
    request
        .argument(repo.as_str())
        .argument(directory.to_string_lossy())
}

fn fetch_request(directory: &Path) -> ProcessRequest {
    let request = git_request()
        .argument("-c")
        .argument(format!("safe.directory={}", directory.to_string_lossy()))
        .argument("-C")
        .argument(directory.to_string_lossy());
    request.arguments(["fetch", "--quiet", "--prune", "origin"])
}

async fn checkout<Run: Execute>(
    runner: &Run,
    repo: &RepoUrl,
    directory: &Path,
) -> Result<(), Reason> {
    let cloned = exists(&directory.join(".git")).await?;
    let request = if cloned {
        fetch_request(directory)
    } else {
        clone_request(repo, directory)
    };
    let output = runner.execute(&request, GIT_TIMEOUT).await?;
    cli::succeeded(&output, "git")
}

async fn current(path: &Path) -> Result<Option<String>, Reason> {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => Ok(Some(text)),
        Err(failure) if failure.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(failure) => Err(Reason::new(&failure.kind())),
    }
}

async fn replace(path: &Path, text: &FileText) -> Result<(), Reason> {
    let kind = |failure: std::io::Error| Reason::new(&failure.kind());
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(kind)?;
    }
    let temporary = path.with_extension("partial");
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)
        .await
        .map_err(kind)?;
    file.write_all(text.as_str().as_bytes())
        .await
        .map_err(kind)?;
    file.flush().await.map_err(kind)?;
    tokio::fs::rename(&temporary, path).await.map_err(kind)
}

async fn store(path: &Path, text: &FileText, existing: Existing) -> Result<Written, Reason> {
    let old = current(path).await?;
    match (old, existing) {
        (Some(_), Existing::Keep) => Ok(Written::Unchanged),
        (Some(old), _) if old == text.as_str() => Ok(Written::Unchanged),
        _ => replace(path, text).await.map(|()| Written::Changed),
    }
}

impl<Run: Execute> HostFiles for LocalHost<Run> {
    async fn ensure_age_key(&self) -> Result<HostKey, BootstrapError> {
        let path = &self.layout.key;
        generate(&self.runner, path)
            .await
            .map_err(BootstrapError::AgeKey)?;
        let recipient = recipient_of(&self.runner, path)
            .await
            .map_err(BootstrapError::AgeKey)?;
        let location = HostPath::new(path.to_string_lossy())?;
        Ok(HostKey::new(recipient, location))
    }

    async fn ensure_checkout(&self, repo: &RepoUrl) -> Result<(), BootstrapError> {
        let done = checkout(&self.runner, repo, &self.layout.checkout).await;
        done.map_err(BootstrapError::Checkout)
    }

    async fn fleet_images(&self) -> Result<ImagePins, BootstrapError> {
        super::fleet::pinned_by(&self.layout.checkout).await
    }

    async fn write(
        &self,
        file: &RenderedFile,
        existing: Existing,
    ) -> Result<Written, BootstrapError> {
        let path = self.layout.stacks.join(file.path().as_str());
        let stored = store(&path, file.text(), existing).await;
        stored.map_err(BootstrapError::Write)
    }
}

impl<Run: Execute> RenderHost for LocalHost<Run> {
    async fn age_key(&self) -> Result<HostKey, BootstrapError> {
        let path = &self.layout.key;
        let present = exists(path).await.map_err(BootstrapError::AgeKey)?;
        let missing = Reason::new(&format!("no age key at {}", path.display()));
        present
            .then_some(())
            .ok_or(BootstrapError::AgeKey(missing))?;
        let recipient = recipient_of(&self.runner, path)
            .await
            .map_err(BootstrapError::AgeKey)?;
        Ok(HostKey::new(
            recipient,
            HostPath::new(path.to_string_lossy())?,
        ))
    }

    async fn has_file(&self, path: &RepoPath) -> Result<bool, BootstrapError> {
        let found = exists(&self.layout.stacks.join(path.as_str())).await;
        found.map_err(BootstrapError::Write)
    }
}
