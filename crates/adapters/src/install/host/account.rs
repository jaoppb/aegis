//! The `aegis` user on the host: looking it up, creating it, and handing the files of an install
//! over to it.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_application::{
    ACCOUNT_NAME, AgentAccount, CreateUser, Execute, Fix, Fixes, GroupId, HostAccount,
    InstallError, OwnerId, ProcessRequest, Program, RUNTIME_DIRECTORY, Reason, STATE_ROOT,
    Surroundings,
};

use aegis_domain::HostPath;

use super::daemon::{self, Claim};
use super::{Docker, Layout, LocalHost};
use crate::cli;

/// How long `getent`, `useradd`, `chown`, `install` and `systemd-tmpfiles` may take. A recursive
/// `chown` of a large checkout is the slowest.
const ACCOUNT_TIMEOUT: Duration = Duration::from_mins(5);

/// What the programs of this module inherit.
const INHERITED: [&str; 1] = ["PATH"];

fn request(program: &str, arguments: &[&str]) -> ProcessRequest {
    let request = ProcessRequest::new(Program::new(program), Surroundings::only(&INHERITED));
    request.arguments(arguments.iter().copied())
}

/// The ids `getent` printed for the user.
pub(super) struct Known {
    owner: OwnerId,
    group: GroupId,
}

impl Known {
    pub(super) const fn owner(&self) -> OwnerId {
        self.owner
    }

    pub(super) const fn group(&self) -> GroupId {
        self.group
    }
}

/// The uid and gid in the line `getent passwd` prints, or none when it is not one.
fn parse_passwd(line: &str) -> Option<Known> {
    let mut fields = line.trim().split(':').skip(2);
    let owner = OwnerId::new(fields.next()?.parse().ok()?);
    let group = GroupId::new(fields.next()?.parse().ok()?);
    Some(Known { owner, group })
}

async fn lookup<Run: Execute>(runner: &Run) -> Result<Option<Known>, Reason> {
    let request = request("getent", &["passwd", ACCOUNT_NAME]);
    let output = runner.execute(&request, ACCOUNT_TIMEOUT).await?;
    if output.exit().exit_code() == Some(2) {
        return Ok(None);
    }
    cli::succeeded(&output, "getent")?;
    let printed = String::from_utf8_lossy(output.stdout());
    let found = parse_passwd(&printed);
    found
        .map(Some)
        .ok_or_else(|| Reason::new(&"getent printed no uid and gid"))
}

async fn create<Run: Execute>(runner: &Run) -> Result<(), Reason> {
    let arguments = [
        "--system",
        "--user-group",
        "--home-dir",
        STATE_ROOT,
        "--shell",
        "/usr/sbin/nologin",
        ACCOUNT_NAME,
    ];
    let request = request("useradd", &arguments);
    let output = runner.execute(&request, ACCOUNT_TIMEOUT).await?;
    cli::succeeded(&output, "useradd")
}

const fn account_error(failure: Reason) -> InstallError {
    InstallError::Account(failure)
}

const fn handover_error(failure: Reason) -> InstallError {
    InstallError::Handover(failure)
}

/// The user, created first when it is missing and `policy` says so.
async fn find<Run: Execute>(runner: &Run, policy: CreateUser) -> Result<Known, InstallError> {
    let first = lookup(runner).await.map_err(account_error)?;
    if let Some(known) = first {
        return Ok(known);
    }
    if policy == CreateUser::Refuse {
        return Err(InstallError::NoAccount);
    }
    create(runner).await.map_err(account_error)?;
    let again = lookup(runner).await.map_err(account_error)?;
    again.ok_or(InstallError::NoAccount)
}

/// The group that owns the Docker socket, which the agent joins to reach it.
async fn socket_group(socket: &Path) -> Result<GroupId, InstallError> {
    let metadata = tokio::fs::metadata(socket).await;
    let unreadable = |failure: std::io::Error| Reason::new(&failure.kind());
    let metadata = metadata.map_err(|failure| InstallError::DockerSocket(unreadable(failure)))?;
    let group = GroupId::new(metadata.gid());
    let shared = !group.is_root();
    shared.then_some(group).ok_or_else(|| {
        InstallError::DockerSocket(Reason::new(&format!(
            "{} belongs to root's group, so the agent cannot be given access to it by a group; \
             give it to the `docker` group",
            socket.display()
        )))
    })
}

async fn owner_of(path: &Path) -> Result<Option<OwnerId>, Reason> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) => Ok(Some(OwnerId::new(metadata.uid()))),
        Err(failure) if failure.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(failure) => Err(Reason::new(&failure.kind())),
    }
}

async fn exists(path: &Path) -> Result<bool, Reason> {
    let found = tokio::fs::try_exists(path).await;
    found.map_err(|failure| Reason::new(&failure.kind()))
}

fn host_path(path: &Path) -> Result<HostPath, Reason> {
    HostPath::new(path.to_string_lossy()).map_err(|failure| Reason::new(&failure))
}

impl Layout {
    /// The directories whose owner decides whether the `aegis` user can use an install.
    fn owned_places(&self) -> Vec<PathBuf> {
        let key_directory = self.key.parent().map(Path::to_path_buf);
        let mut places = vec![self.extra.system.state.clone(), self.checkout.clone()];
        places.push(self.checkout.join(".git"));
        places.push(self.stacks.clone());
        places.extend(key_directory);
        places.extend(self.extra.ssh.clone());
        places
    }

    /// The directories of Aegis's own, which a hand-over gives to the user.
    fn handed_places(&self) -> Vec<PathBuf> {
        let state = self.extra.system.state.clone();
        let places = vec![state, self.checkout.clone(), self.stacks.clone()];
        [places, vec![self.extra.agent_state.clone()]].concat()
    }

    /// Whether `--chown` may change `path`: it is Aegis's own, inside the state directory or the
    /// checkout.
    fn is_own(&self, path: &Path) -> bool {
        path.starts_with(&self.extra.system.state)
            || self.extra.agent_state == path
            || self.checkout == path
            || self.extra.system.runtime == path
    }
}

/// The fix for the foreign directory `place`.
fn fix_for(layout: &Layout, place: &Path) -> Result<Fix, Reason> {
    let path = host_path(place)?;
    let own = layout.is_own(place);
    if own {
        return Ok(Fix::Own(path));
    }
    Ok(Fix::OwnElsewhere(path))
}

/// What an existing install needs for the user, collected place by place.
struct Found {
    covered: Vec<PathBuf>,
    fixes: Fixes,
}

impl Found {
    const fn none() -> Self {
        Self {
            covered: Vec::new(),
            fixes: Fixes::none(),
        }
    }

    fn covers(&self, place: &Path) -> bool {
        self.covered.iter().any(|done| place.starts_with(done))
    }

    fn record(&mut self, fix: Fix, place: PathBuf) {
        self.fixes = std::mem::take(&mut self.fixes).with(fix);
        self.covered.push(place);
    }
}

/// The user and the layout an install is audited against.
struct Audit<'host> {
    layout: &'host Layout,
    account: &'host AgentAccount,
}

/// Record a fix for `place` when it exists, belongs to another user and no earlier fix covers it.
async fn consider(audit: &Audit<'_>, place: PathBuf, found: &mut Found) -> Result<(), Reason> {
    let owner = owner_of(&place).await?;
    let foreign = owner.is_some_and(|owner| !audit.account.owns(owner));
    if !foreign || found.covers(&place) {
        return Ok(());
    }
    found.record(fix_for(audit.layout, &place)?, place);
    Ok(())
}

/// The file type bits of a mode, and the value of a directory.
const FILE_TYPE: u32 = 0o17_0000;
const DIRECTORY: u32 = 0o04_0000;

/// An entry of a directory: who owns it and, for a directory (a link is not followed), where it is.
struct Child {
    owner: OwnerId,
    directory: Option<PathBuf>,
}

fn unreadable(failure: &std::io::Error) -> Reason {
    Reason::new(&failure.kind())
}

/// The entries of `directory`, none when it does not exist.
async fn children(directory: &Path) -> Result<Vec<Child>, Reason> {
    let mut found = Vec::new();
    let opened = tokio::fs::read_dir(directory).await;
    let mut entries = match opened {
        Err(failure) if failure.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        other => other.map_err(|failure| unreadable(&failure))?,
    };
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|cause| unreadable(&cause))?
    {
        let metadata = tokio::fs::symlink_metadata(entry.path())
            .await
            .map_err(|cause| unreadable(&cause))?;
        found.push(Child {
            owner: OwnerId::new(metadata.uid()),
            directory: (metadata.mode() & FILE_TYPE == DIRECTORY).then(|| entry.path()),
        });
    }
    Ok(found)
}

/// What a look into one directory found.
enum Scan {
    /// An entry belongs to another user.
    Foreign,
    /// Every entry is the user's; these are the directories to look into next.
    Clean(Vec<PathBuf>),
}

async fn scan(audit: &Audit<'_>, directory: &Path) -> Result<Scan, Reason> {
    let entries = children(directory).await?;
    if entries.iter().any(|entry| !audit.account.owns(entry.owner)) {
        return Ok(Scan::Foreign);
    }
    Ok(Scan::Clean(
        entries
            .into_iter()
            .filter_map(|entry| entry.directory)
            .collect(),
    ))
}

/// Whether `root` or anything below it belongs to another user than the account.
async fn holds_foreign(audit: &Audit<'_>, root: &Path) -> Result<bool, Reason> {
    let owner = owner_of(root).await?;
    if owner.is_some_and(|owner| !audit.account.owns(owner)) {
        return Ok(true);
    }
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        match scan(audit, &directory).await? {
            Scan::Foreign => return Ok(true),
            Scan::Clean(next) => pending.extend(next),
        }
    }
    Ok(false)
}

/// Record a fix for the runtime directory when anything a root agent left in it is not the
/// user's, since the agent could neither read nor remove it.
async fn consider_runtime(audit: &Audit<'_>, found: &mut Found) -> Result<(), Reason> {
    let place = audit.layout.extra.system.runtime.clone();
    if found.covers(&place) || !holds_foreign(audit, &place).await? {
        return Ok(());
    }
    found.record(fix_for(audit.layout, &place)?, place);
    Ok(())
}

/// `fixes` and, when only an earlier install's age key exists, the step that copies it.
async fn key_copy(layout: &Layout, fixes: Fixes) -> Result<Fixes, Reason> {
    let Some(legacy) = layout.extra.legacy_key.as_ref() else {
        return Ok(fixes);
    };
    let waiting = exists(&layout.key).await?;
    let present = exists(legacy).await?;
    let copy = !waiting && present && *legacy != layout.key;
    if !copy {
        return Ok(fixes);
    }
    Ok(fixes.with(Fix::CopyKey(host_path(legacy)?, host_path(&layout.key)?)))
}

async fn foreign(audit: &Audit<'_>) -> Result<Fixes, Reason> {
    let mut found = Found::none();
    for place in audit.layout.owned_places() {
        consider(audit, place, &mut found).await?;
    }
    consider_runtime(audit, &mut found).await?;
    key_copy(audit.layout, found.fixes).await
}

async fn run<Run: Execute>(
    runner: &Run,
    program: &str,
    arguments: &[String],
) -> Result<(), Reason> {
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let request = request(program, &arguments);
    let output = runner.execute(&request, ACCOUNT_TIMEOUT).await?;
    cli::succeeded(&output, program)
}

fn chown_arguments(account: &AgentAccount, path: &HostPath) -> Vec<String> {
    let words = ["-R", "-h", &account.user(), path.as_str()];
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn install_arguments(account: &AgentAccount, source: &HostPath, target: &HostPath) -> Vec<String> {
    let (uid, gid) = (account.uid(), account.gid());
    let words = [
        "-D",
        "-m",
        "0600",
        "-o",
        &uid,
        "-g",
        &gid,
        source.as_str(),
        target.as_str(),
    ];
    words.iter().map(|word| (*word).to_owned()).collect()
}

async fn run_fix<Run: Execute>(
    runner: &Run,
    fix: &Fix,
    account: &AgentAccount,
) -> Result<(), Reason> {
    match fix {
        Fix::Own(path) | Fix::OwnElsewhere(path) => {
            run(runner, "chown", &chown_arguments(account, path)).await
        }
        Fix::CopyKey(source, target) => {
            run(
                runner,
                "install",
                &install_arguments(account, source, target),
            )
            .await
        }
    }
}

async fn apply_all<Run: Execute>(
    runner: &Run,
    fixes: &Fixes,
    account: &AgentAccount,
) -> Result<(), Reason> {
    for fix in fixes {
        run_fix(runner, fix, account).await?;
    }
    Ok(())
}

/// Write the tmpfiles.d line that recreates the agent's runtime directory at every boot, and
/// create it now.
async fn runtime_directory<Run: Execute>(runner: &Run, tmpfiles: &Path) -> Result<(), Reason> {
    let line = format!("d {RUNTIME_DIRECTORY} 0700 {ACCOUNT_NAME} {ACCOUNT_NAME} -\n");
    let current = tokio::fs::read_to_string(tmpfiles).await.ok();
    let stale = current.as_deref() != Some(line.as_str());
    if stale {
        let written = tokio::fs::write(tmpfiles, &line).await;
        written.map_err(|failure| Reason::new(&failure.kind()))?;
    }
    let arguments = [
        "--create".to_owned(),
        tmpfiles.to_string_lossy().into_owned(),
    ];
    run(runner, "systemd-tmpfiles", &arguments).await
}

fn runtime_help(failure: &Reason) -> Reason {
    Reason::new(&format!(
        "the runtime directory {RUNTIME_DIRECTORY} must exist at every boot, owned by \
         {ACCOUNT_NAME} (`d {RUNTIME_DIRECTORY} 0700 {ACCOUNT_NAME} {ACCOUNT_NAME} -` in a \
         tmpfiles.d file): {failure}"
    ))
}

/// Give `place`, when it exists, with everything in it, to the user.
async fn own<Run: Execute>(
    runner: &Run,
    place: &Path,
    account: &AgentAccount,
) -> Result<(), Reason> {
    if owner_of(place).await?.is_none() {
        return Ok(());
    }
    run_fix(runner, &Fix::Own(host_path(place)?), account).await
}

async fn give<Run: Execute>(host: &LocalHost<Run>, account: &AgentAccount) -> Result<(), Reason> {
    let state = &host.layout.extra.system.state;
    let made = tokio::fs::create_dir_all(state).await;
    made.map_err(|failure| Reason::new(&failure.kind()))?;
    let made = tokio::fs::create_dir_all(&host.layout.extra.agent_state).await;
    made.map_err(|failure| Reason::new(&failure.kind()))?;
    for place in host.layout.handed_places() {
        own(&host.runner, &place, account).await?;
    }
    let tmpfiles = &host.layout.extra.system.tmpfiles;
    let made = runtime_directory(&host.runner, tmpfiles).await;
    made.map_err(|failure| runtime_help(&failure))
}

/// The account of `known`, reaching the rootless daemon of `claim` or else the rootful one.
async fn reached(
    known: &Known,
    claim: Option<Claim>,
    docker: &Docker,
) -> Result<AgentAccount, InstallError> {
    let Some(claim) = claim else {
        let group = socket_group(&docker.socket).await?;
        return Ok(AgentAccount::new(known.owner, known.group, group));
    };
    let rootless = daemon::verified(&claim, known, &docker.environment).await?;
    Ok(AgentAccount::rootless(known.owner, known.group, rootless))
}

impl<Run: Execute> HostAccount for LocalHost<Run> {
    async fn account(&self, policy: CreateUser) -> Result<AgentAccount, InstallError> {
        let docker = &self.layout.extra.system.docker;
        let claim = daemon::selected(&docker.environment, &docker.runtimes)?;
        let known = find(&self.runner, policy).await?;
        reached(&known, claim, docker).await
    }

    async fn fixes(&self, account: &AgentAccount) -> Result<Fixes, InstallError> {
        let audit = Audit {
            layout: &self.layout,
            account,
        };
        foreign(&audit).await.map_err(account_error)
    }

    async fn apply(&self, fixes: &Fixes, account: &AgentAccount) -> Result<(), InstallError> {
        let applied = apply_all(&self.runner, fixes, account).await;
        applied.map_err(handover_error)
    }

    async fn hand_over(&self, account: &AgentAccount) -> Result<(), InstallError> {
        give(self, account).await.map_err(handover_error)
    }
}
