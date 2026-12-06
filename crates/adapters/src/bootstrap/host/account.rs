//! The `aegis` user on the host: looking it up, creating it, and handing the files of an install
//! over to it.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aegis_application::{
    ACCOUNT_NAME, AgentAccount, BootstrapError, CreateUser, Execute, Fix, Fixes, GroupId,
    HostAccount, OwnerId, ProcessRequest, Program, RUNTIME_DIRECTORY, Reason, STATE_ROOT,
    Surroundings,
};

use aegis_domain::HostPath;

use super::{Layout, LocalHost};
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

/// The `uid` and `gid` of the user `getent` prints a line for, or none when it prints nothing.
fn parse_passwd(line: &str) -> Option<(u32, u32)> {
    let mut fields = line.trim().split(':').skip(2);
    let uid = fields.next()?.parse().ok()?;
    let gid = fields.next()?.parse().ok()?;
    Some((uid, gid))
}

async fn lookup<Run: Execute>(runner: &Run) -> Result<Option<(OwnerId, GroupId)>, Reason> {
    let request = request("getent", &["passwd", ACCOUNT_NAME]);
    let output = runner.execute(&request, ACCOUNT_TIMEOUT).await?;
    if output.exit().exit_code() == Some(2) {
        return Ok(None);
    }
    cli::succeeded(&output, "getent")?;
    let printed = String::from_utf8_lossy(output.stdout());
    let found = parse_passwd(&printed);
    let found = found.ok_or_else(|| Reason::new(&"getent printed no uid and gid"))?;
    Ok(Some((OwnerId::new(found.0), GroupId::new(found.1))))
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
    let output = runner
        .execute(&request("useradd", &arguments), ACCOUNT_TIMEOUT)
        .await?;
    cli::succeeded(&output, "useradd")
}

/// The group that owns the Docker socket, which the agent joins to reach it.
async fn socket_group(socket: &Path) -> Result<GroupId, BootstrapError> {
    let metadata = tokio::fs::metadata(socket).await;
    let metadata =
        metadata.map_err(|failure| BootstrapError::DockerSocket(Reason::new(&failure.kind())))?;
    let group = GroupId::new(metadata.gid());
    if group.is_root() {
        return Err(BootstrapError::DockerSocket(Reason::new(&format!(
            "{} belongs to root's group, so the agent cannot be given access to it by a group; \
             give it to the `docker` group",
            socket.display()
        ))));
    }
    Ok(group)
}

async fn owner_of(path: &Path) -> Result<Option<OwnerId>, Reason> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) => Ok(Some(OwnerId::new(metadata.uid()))),
        Err(failure) if failure.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(failure) => Err(Reason::new(&failure.kind())),
    }
}

fn host_path(path: &Path) -> Result<HostPath, Reason> {
    HostPath::new(path.to_string_lossy()).map_err(|failure| Reason::new(&failure))
}

fn reason(failure: &Reason) -> BootstrapError {
    BootstrapError::Account(failure.clone())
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

    /// Whether `path` is inside the state directory, which `--chown` may change.
    fn is_state(&self, path: &Path) -> bool {
        path.starts_with(&self.extra.system.state)
    }

    /// The directories of Aegis's own, which a hand-over gives to the user.
    fn handed_places(&self) -> Vec<PathBuf> {
        let state = self.extra.system.state.clone();
        vec![state, self.checkout.clone(), self.stacks.clone()]
    }
}

impl<Run: Execute> LocalHost<Run> {
    async fn foreign(&self, account: &AgentAccount) -> Result<Fixes, Reason> {
        let layout = &self.layout;
        let mut covered: Vec<PathBuf> = Vec::new();
        let mut fixes = Fixes::none();
        for place in layout.owned_places() {
            let Some(owner) = owner_of(&place).await? else {
                continue;
            };
            if account.owns(owner) || covered.iter().any(|done| place.starts_with(done)) {
                continue;
            }
            let path = host_path(&place)?;
            fixes = fixes.with(if layout.is_state(&place) || layout.checkout == place {
                Fix::Own(path)
            } else {
                Fix::OwnElsewhere(path)
            });
            covered.push(place);
        }
        Ok(self.with_key_copy(fixes).await?)
    }

    /// `fixes` and, when only an earlier install's age key exists, the step that copies it.
    async fn with_key_copy(&self, fixes: Fixes) -> Result<Fixes, Reason> {
        let layout = &self.layout;
        let Some(legacy) = layout.extra.legacy_key.as_ref() else {
            return Ok(fixes);
        };
        let waiting = tokio::fs::try_exists(&layout.key).await;
        let waiting = waiting.map_err(|failure| Reason::new(&failure.kind()))?;
        let present = tokio::fs::try_exists(legacy).await;
        let present = present.map_err(|failure| Reason::new(&failure.kind()))?;
        if waiting || !present || *legacy == layout.key {
            return Ok(fixes);
        }
        Ok(fixes.with(Fix::CopyKey(host_path(legacy)?, host_path(&layout.key)?)))
    }

    async fn run(&self, program: &str, arguments: &[String]) -> Result<(), Reason> {
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        let output = self
            .runner
            .execute(&request(program, &arguments), ACCOUNT_TIMEOUT)
            .await?;
        cli::succeeded(&output, program)
    }

    async fn run_fix(&self, fix: &Fix, account: &AgentAccount) -> Result<(), Reason> {
        let user = account.user();
        let words = |texts: &[&str]| texts.iter().map(|text| (*text).to_owned()).collect();
        match fix {
            Fix::Own(path) | Fix::OwnElsewhere(path) => {
                let arguments: Vec<String> = words(&["-R", "-h", &user, path.as_str()]);
                self.run("chown", &arguments).await
            }
            Fix::CopyKey(from, to) => {
                let (uid, gid) = (account.uid(), account.gid());
                let arguments: Vec<String> = words(&[
                    "-D",
                    "-m",
                    "0600",
                    "-o",
                    &uid,
                    "-g",
                    &gid,
                    from.as_str(),
                    to.as_str(),
                ]);
                self.run("install", &arguments).await
            }
        }
    }

    /// Write the tmpfiles.d line that recreates the agent's runtime directory at every boot, and
    /// create it now.
    async fn runtime_directory(&self) -> Result<(), Reason> {
        let path = &self.layout.extra.system.tmpfiles;
        let line = format!("d {RUNTIME_DIRECTORY} 0700 {ACCOUNT_NAME} {ACCOUNT_NAME} -\n");
        let current = tokio::fs::read_to_string(path).await.ok();
        if current.as_deref() != Some(line.as_str()) {
            tokio::fs::write(path, &line)
                .await
                .map_err(|failure| Reason::new(&failure.kind()))?;
        }
        self.run(
            "systemd-tmpfiles",
            &["--create".to_owned(), path.to_string_lossy().into_owned()],
        )
        .await
    }
}

fn handover(failure: &Reason) -> BootstrapError {
    BootstrapError::Handover(failure.clone())
}

impl<Run: Execute> HostAccount for LocalHost<Run> {
    async fn account(&self, policy: CreateUser) -> Result<AgentAccount, BootstrapError> {
        let mut found = lookup(&self.runner)
            .await
            .map_err(|failure| reason(&failure))?;
        if found.is_none() && policy == CreateUser::Create {
            create(&self.runner)
                .await
                .map_err(|failure| reason(&failure))?;
            found = lookup(&self.runner)
                .await
                .map_err(|failure| reason(&failure))?;
        }
        let (owner, group) = found.ok_or(BootstrapError::NoAccount)?;
        let docker = socket_group(&self.layout.extra.system.socket).await?;
        Ok(AgentAccount::new(owner, group, docker))
    }

    async fn fixes(&self, account: &AgentAccount) -> Result<Fixes, BootstrapError> {
        self.foreign(account)
            .await
            .map_err(|failure| reason(&failure))
    }

    async fn apply(&self, fixes: &Fixes, account: &AgentAccount) -> Result<(), BootstrapError> {
        for fix in fixes {
            self.run_fix(fix, account)
                .await
                .map_err(|failure| handover(&failure))?;
        }
        Ok(())
    }

    async fn hand_over(&self, account: &AgentAccount) -> Result<(), BootstrapError> {
        let state = &self.layout.extra.system.state;
        let made = tokio::fs::create_dir_all(state).await;
        made.map_err(|failure| handover(&Reason::new(&failure.kind())))?;
        for place in self.layout.handed_places() {
            if owner_of(&place)
                .await
                .map_err(|failure| handover(&failure))?
                .is_none()
            {
                continue;
            }
            let fix = Fix::Own(host_path(&place).map_err(|failure| handover(&failure))?);
            self.run_fix(&fix, account)
                .await
                .map_err(|failure| handover(&failure))?;
        }
        let made = self.runtime_directory().await;
        made.map_err(|failure| {
            handover(&Reason::new(&format!(
                "the runtime directory {RUNTIME_DIRECTORY} must exist at every boot, owned by \
             {ACCOUNT_NAME} (`d {RUNTIME_DIRECTORY} 0700 {ACCOUNT_NAME} {ACCOUNT_NAME} -` in a \
             tmpfiles.d file): {failure}"
            )))
        })
    }
}
