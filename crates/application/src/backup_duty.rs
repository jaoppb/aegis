//! The backup duty of a host: visit the stacks of the repository that declare `[backup]` and keep
//! what is remembered of their failures between visits.

use std::collections::BTreeMap;

use aegis_domain::{
    BackupPolicy, BackupStatus, HostName, HostPath, RepoPath, Stack, StackName, StackState,
};

use crate::backup::{BackupDocker, Backups, Calendar, Failure, Subject, Tended, Vault};
use crate::outcome::Outcome;
use crate::reconcile::Repository;
use crate::source::Reason;

/// What is remembered of the stacks whose last backup failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Failures(BTreeMap<StackName, Failure>);

impl Failures {
    fn for_stack(&self, stack: &StackName) -> Option<&Failure> {
        self.0.get(stack)
    }
}

/// How the backups of one stack stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackBackup {
    directory: RepoPath,
    status: BackupStatus,
}

impl StackBackup {
    /// The `status` of the stack in `directory`.
    #[must_use]
    pub const fn new(directory: RepoPath, status: BackupStatus) -> Self {
        Self { directory, status }
    }

    /// The stack directory, such as `hosts/jao-server/vaultwarden`.
    #[must_use]
    pub const fn directory(&self) -> &RepoPath {
        &self.directory
    }

    /// How its backups stand.
    #[must_use]
    pub const fn status(&self) -> &BackupStatus {
        &self.status
    }
}

/// The standing of the backups of every stack that declares them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackBackups(Vec<StackBackup>);

impl StackBackups {
    /// The `standings`, in order.
    #[must_use]
    pub const fn new(standings: Vec<StackBackup>) -> Self {
        Self(standings)
    }

    /// The standings in order.
    pub fn iter(&self) -> std::slice::Iter<'_, StackBackup> {
        self.0.iter()
    }

    /// The standing of the stack in `directory`, when it backs up.
    #[must_use]
    pub fn for_directory(&self, directory: &RepoPath) -> Option<&BackupStatus> {
        let found = self.0.iter().find(|each| each.directory == *directory);
        found.map(StackBackup::status)
    }
}

impl<'items> IntoIterator for &'items StackBackups {
    type Item = &'items StackBackup;
    type IntoIter = std::slice::Iter<'items, StackBackup>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// What one visit of the host's stacks found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Round {
    backups: StackBackups,
    failures: Failures,
}

impl Round {
    /// How the backups of each stack stand.
    #[must_use]
    pub const fn backups(&self) -> &StackBackups {
        &self.backups
    }

    /// The failures to remember for the next round.
    #[must_use]
    pub const fn failures(&self) -> &Failures {
        &self.failures
    }

    fn record(&mut self, planned: &Planned<'_>, tended: &Tended) {
        let status = tended.status().clone();
        self.backups
            .0
            .push(StackBackup::new(planned.directory.clone(), status));
        let name = planned.name.clone();
        self.failures
            .0
            .extend(tended.failure().map(|each| (name, each.clone())));
    }
}

/// A stack that declares backups, and where it lives.
struct Planned<'plan> {
    directory: RepoPath,
    name: &'plan StackName,
    policy: &'plan BackupPolicy,
}

/// Visits the stacks of one host and backs up the ones that are due.
#[derive(Debug)]
pub struct Duty<Docker, Store, Time> {
    host: HostName,
    backups: Backups<Docker, Store, Time>,
    repository: Repository,
    checkout: Option<HostPath>,
}

impl<Docker, Store, Time> Duty<Docker, Store, Time> {
    /// The duty of `host`: it reads stacks through `repository` and backs them up with `backups`.
    #[must_use]
    pub const fn new(
        host: HostName,
        backups: Backups<Docker, Store, Time>,
        repository: Repository,
    ) -> Self {
        Self {
            host,
            backups,
            repository,
            checkout: None,
        }
    }

    /// The same duty that refuses a destination inside `checkout`, so a backup never lands in git.
    #[must_use]
    pub fn keeping_out_of(self, checkout: HostPath) -> Self {
        Self {
            checkout: Some(checkout),
            ..self
        }
    }

    fn planned<'outcome>(&self, outcome: &'outcome Outcome) -> Vec<Planned<'outcome>> {
        let parent = RepoPath::hosts_root().listed(self.host.as_str());
        let hosts = outcome.state().hosts().iter();
        let own = hosts.filter(|host| *host.name() == self.host);
        let stacks = own.flat_map(|host| host.stacks().iter());
        let active = stacks.filter(|stack| stack.policy().state() == StackState::Active);
        active.filter_map(|stack| plan(&parent, stack)).collect()
    }

    fn is_inside_checkout(&self, subject: &Subject<'_>) -> bool {
        let destination = subject.policy().destination().as_str();
        let inside = |checkout: &HostPath| within(checkout.as_str(), destination);
        self.checkout.as_ref().is_some_and(inside)
    }
}

/// Whether `path` is `root` or lies below it.
fn within(root: &str, path: &str) -> bool {
    let root = root.trim_end_matches('/');
    path == root || path.starts_with(&format!("{root}/"))
}

fn plan<'stack>(parent: &RepoPath, stack: &'stack Stack) -> Option<Planned<'stack>> {
    let policy = stack.policy().backup()?;
    Some(Planned {
        directory: parent.listed(stack.name().as_str()),
        name: stack.name(),
        policy,
    })
}

impl<Docker, Store, Time> Duty<Docker, Store, Time>
where
    Docker: BackupDocker + Sync,
    Store: Vault + Sync,
    Time: Calendar + Sync,
{
    /// Visit every stack of the host that declares backups, back up the ones that are due and
    /// report how each one stands. `memory` holds the failures of the round before.
    pub async fn tend(&self, memory: &Failures) -> Round {
        let outcome = self.repository.load();
        tend_all(self, &self.planned(&outcome), memory).await
    }
}

async fn tend_all<Docker, Store, Time>(
    duty: &Duty<Docker, Store, Time>,
    planned: &[Planned<'_>],
    memory: &Failures,
) -> Round
where
    Docker: BackupDocker + Sync,
    Store: Vault + Sync,
    Time: Calendar + Sync,
{
    let mut round = Round::default();
    for each in planned {
        let tended = visit(duty, each, memory).await;
        round.record(each, &tended);
    }
    round
}

async fn visit<Docker, Store, Time>(
    duty: &Duty<Docker, Store, Time>,
    planned: &Planned<'_>,
    memory: &Failures,
) -> Tended
where
    Docker: BackupDocker + Sync,
    Store: Vault + Sync,
    Time: Calendar + Sync,
{
    let subject = Subject::new(planned.name, planned.policy).after(memory.for_stack(planned.name));
    if duty.is_inside_checkout(&subject) {
        let reason = Reason::new(&"the destination is inside the repository checkout");
        return duty.backups.refuse(&subject, &reason);
    }
    duty.backups.tend(&subject).await
}
