//! The dedicated `aegis` user everything Aegis owns on a host runs as, and how install hands a
//! host over to it.

use std::fmt;
use std::future::Future;

use aegis_domain::HostPath;

use super::{HostKey, HostSide, InstallError, RootlessDaemon};
use crate::owner::{GroupId, OwnerId};

/// The name of the user and of its group.
pub const ACCOUNT_NAME: &str = "aegis";

/// The home of the user on the host, which holds the checkout, the stacks and the age key.
pub const STATE_ROOT: &str = "/var/lib/aegis";

/// The home directory the user has inside the images.
pub const CONTAINER_HOME: &str = "/var/lib/aegis/home";

/// The command that creates the user, as a person runs it.
pub const CREATE_COMMAND: &str = "useradd --system --user-group --home-dir /var/lib/aegis \
                                  --shell /usr/sbin/nologin aegis";

/// The `user:` of a service on a rootless daemon: root of its user namespace, which on the host
/// is the user who runs the daemon.
const NAMESPACE_ROOT: &str = "0:0";

/// How the agent reaches the Docker daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DockerReach {
    /// A rootful daemon, whose socket this group owns.
    Group(GroupId),
    /// A rootless daemon run by the `aegis` user.
    Rootless(RootlessDaemon),
}

/// The user the agent and the controller run with, and how the agent reaches Docker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAccount {
    owner: OwnerId,
    group: GroupId,
    docker: DockerReach,
}

impl AgentAccount {
    /// The user `owner` of group `group`, whose agent also joins the group `docker` that owns the
    /// Docker socket.
    #[must_use]
    pub const fn new(owner: OwnerId, group: GroupId, docker: GroupId) -> Self {
        Self {
            owner,
            group,
            docker: DockerReach::Group(docker),
        }
    }

    /// The user `owner` of group `group`, who runs the rootless `daemon`.
    #[must_use]
    pub const fn rootless(owner: OwnerId, group: GroupId, daemon: RootlessDaemon) -> Self {
        Self {
            owner,
            group,
            docker: DockerReach::Rootless(daemon),
        }
    }

    /// Whether `owner` is this user.
    #[must_use]
    pub fn owns(&self, owner: OwnerId) -> bool {
        self.owner == owner
    }

    /// The numeric user id, as `install -o` takes it.
    #[must_use]
    pub fn uid(&self) -> String {
        self.owner.number().to_string()
    }

    /// The numeric group id, as `install -g` takes it.
    #[must_use]
    pub fn gid(&self) -> String {
        self.group.number().to_string()
    }

    /// The user and the group as `uid:gid`, as `chown` takes them.
    #[must_use]
    pub fn user(&self) -> String {
        format!("{}:{}", self.owner.number(), self.group.number())
    }

    /// The `user:` of a service: [`Self::user`], or root of the user namespace on a rootless
    /// daemon.
    #[must_use]
    pub fn service_user(&self) -> String {
        match self.docker {
            DockerReach::Group(_) => self.user(),
            DockerReach::Rootless(_) => NAMESPACE_ROOT.to_owned(),
        }
    }

    /// The `group_add:` entry that reaches the socket of a rootful daemon.
    #[must_use]
    pub fn docker_group(&self) -> Option<String> {
        match &self.docker {
            DockerReach::Group(group) => Some(group.number().to_string()),
            DockerReach::Rootless(_) => None,
        }
    }

    /// The rootless daemon the agent talks to, when the host has one.
    #[must_use]
    pub const fn rootless_daemon(&self) -> Option<&RootlessDaemon> {
        match &self.docker {
            DockerReach::Group(_) => None,
            DockerReach::Rootless(daemon) => Some(daemon),
        }
    }

    /// The `/etc/passwd` of the images: root, and this user with the home the images have.
    #[must_use]
    pub fn passwd(&self) -> String {
        format!(
            "root:x:0:0:root:{CONTAINER_HOME}:/sbin/nologin\n\
             {ACCOUNT_NAME}:x:{}:{}:{ACCOUNT_NAME}:{CONTAINER_HOME}:/sbin/nologin\n",
            self.owner.number(),
            self.group.number(),
        )
    }

    /// The `/etc/group` of the images: root's group and this user's.
    #[must_use]
    pub fn groups(&self) -> String {
        format!("root:x:0:\n{ACCOUNT_NAME}:x:{}:\n", self.group.number())
    }
}

/// The user and the age key of the host, which a stack file is rendered from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostIdentity {
    key: HostKey,
    account: AgentAccount,
}

impl HostIdentity {
    /// The key `key` of a host whose services run as `account`.
    #[must_use]
    pub const fn new(key: HostKey, account: AgentAccount) -> Self {
        Self { key, account }
    }

    /// The age key.
    #[must_use]
    pub const fn key(&self) -> &HostKey {
        &self.key
    }

    /// The user the services run as.
    #[must_use]
    pub const fn account(&self) -> &AgentAccount {
        &self.account
    }
}

/// Whether a missing user is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateUser {
    /// Stop and say which command creates it.
    Refuse,
    /// Run the command.
    Create,
}

/// Whether install fixes what a root-owned install left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handover {
    /// Stop and say which commands fix it.
    Refuse,
    /// Run the commands that only touch Aegis's own directories.
    Apply,
}

/// What a person asked install to do about the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountPolicy {
    create: CreateUser,
    handover: Handover,
}

impl AccountPolicy {
    /// Refuse to create the user and refuse to change an owner.
    #[must_use]
    pub const fn refusing() -> Self {
        Self {
            create: CreateUser::Refuse,
            handover: Handover::Refuse,
        }
    }

    /// The same policy, creating a missing user.
    #[must_use]
    pub const fn creating(self) -> Self {
        Self {
            create: CreateUser::Create,
            ..self
        }
    }

    /// The same policy, changing the owner of Aegis's own files.
    #[must_use]
    pub const fn handing_over(self) -> Self {
        Self {
            handover: Handover::Apply,
            ..self
        }
    }

    /// Whether a missing user is created.
    #[must_use]
    pub const fn create(&self) -> CreateUser {
        self.create
    }
}

/// A step that makes a path usable by the `aegis` user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// Give a directory of Aegis's own, with everything in it, to the user.
    Own(HostPath),
    /// Give a directory elsewhere on the host, which Aegis never changes by itself, to the user.
    OwnElsewhere(HostPath),
    /// Copy the age key a root-owned install made to where the agent reads it.
    CopyKey(HostPath, HostPath),
}

impl Fix {
    /// Whether `--chown` may run this step.
    #[must_use]
    pub const fn is_automatic(&self) -> bool {
        !matches!(self, Self::OwnElsewhere(_))
    }
}

fn chown_line(path: &HostPath) -> String {
    format!("chown -R {ACCOUNT_NAME}:{ACCOUNT_NAME} '{path}'")
}

fn install_line(source: &HostPath, target: &HostPath) -> String {
    format!("install -D -m 0600 -o {ACCOUNT_NAME} -g {ACCOUNT_NAME} '{source}' '{target}'")
}

impl fmt::Display for Fix {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let line = match self {
            Self::Own(path) | Self::OwnElsewhere(path) => chown_line(path),
            Self::CopyKey(source, target) => install_line(source, target),
        };
        formatter.write_str(&line)
    }
}

/// The steps that make an existing install usable by the `aegis` user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fixes(Vec<Fix>);

impl Fixes {
    /// No steps.
    #[must_use]
    pub const fn none() -> Self {
        Self(Vec::new())
    }

    /// The same steps and `fix`.
    #[must_use]
    pub fn with(mut self, fix: Fix) -> Self {
        self.0.push(fix);
        self
    }

    /// Whether nothing needs fixing.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The steps in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Fix> {
        self.0.iter()
    }

    /// Only the steps `--chown` may run.
    #[must_use]
    pub fn automatic(&self) -> Self {
        Self(
            self.0
                .iter()
                .filter(|fix| fix.is_automatic())
                .cloned()
                .collect(),
        )
    }

    /// Only the steps a person has to run.
    #[must_use]
    pub fn manual(&self) -> Self {
        Self(
            self.0
                .iter()
                .filter(|fix| !fix.is_automatic())
                .cloned()
                .collect(),
        )
    }
}

impl<'steps> IntoIterator for &'steps Fixes {
    type Item = &'steps Fix;
    type IntoIter = std::slice::Iter<'steps, Fix>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl fmt::Display for Fixes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|fix| write!(formatter, "\n  {fix}"))
    }
}

/// The user the services run as, and the files that belong to it.
pub trait HostAccount {
    /// The `aegis` user, created first when it is missing and `create` says so, with the group
    /// that owns the Docker socket.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::NoAccount`] for a missing user that is not created,
    /// [`InstallError::Account`] when the user cannot be read or created, and
    /// [`InstallError::DockerSocket`] when no group but root's owns the Docker socket.
    fn account(
        &self,
        create: CreateUser,
    ) -> impl Future<Output = Result<AgentAccount, InstallError>> + Send;

    /// What an existing install still needs for `account` to use it: the directories it does not
    /// own and an age key that is still where a root-owned install put it.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Account`] when a path cannot be inspected.
    fn fixes(
        &self,
        account: &AgentAccount,
    ) -> impl Future<Output = Result<Fixes, InstallError>> + Send;

    /// Run the steps of `fixes`.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Handover`] when a step fails.
    fn apply(
        &self,
        fixes: &Fixes,
        account: &AgentAccount,
    ) -> impl Future<Output = Result<(), InstallError>> + Send;

    /// Give everything install wrote to `account`, and make the runtime directory of the agent
    /// exist at every boot, owned by it.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError::Handover`] when a path cannot be handed over.
    fn hand_over(
        &self,
        account: &AgentAccount,
    ) -> impl Future<Output = Result<(), InstallError>> + Send;
}

/// The user to run as, once an existing install is usable by it: refuse what a person has to fix,
/// and fix the rest when `--chown` was given.
pub(super) async fn settle<Files: HostAccount + Sync>(
    files: &Files,
    policy: AccountPolicy,
) -> Result<AgentAccount, InstallError> {
    let account = files.account(policy.create()).await?;
    let found = files.fixes(&account).await?;
    let remaining = if policy.applies() {
        files.apply(&found.automatic(), &account).await?;
        found.manual()
    } else {
        found
    };
    let usable = remaining.is_empty();
    usable
        .then_some(account)
        .ok_or(InstallError::NotOwned(remaining))
}

impl<Files, Cipher> HostSide<Files, Cipher> {
    /// The same ports with `policy` for the user.
    #[must_use]
    pub const fn with_policy(mut self, policy: AccountPolicy) -> Self {
        self.policy = policy;
        self
    }
}

impl AccountPolicy {
    const fn applies(self) -> bool {
        matches!(self.handover, Handover::Apply)
    }
}
