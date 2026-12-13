//! The restore use case: put an archive of a volume back, with the stack stopped for it.
//!
//! The archive arrives already decrypted and spooled to a file on the host, so the agent never
//! holds a private key. It is checked before anything is touched. The old data is kept in a safety
//! volume until the stack has been healthy on the restored data, and put back when it is not. A
//! stack that was stopped is always started again, and the verdict says exactly what state the
//! stack and the volume are in.

use std::future::Future;
use std::time::Duration;

use aegis_domain::{
    Archive, Archives, BackupPolicy, Detail, HostName, HostPath, ProjectName, StackName,
    StackState, ValueError, VolumeName,
};

use crate::backup::{BackupDocker, Calendar, Vault, VolumeSource};
use crate::outcome::Outcome;
use crate::reconcile::Repository;
use crate::source::Reason;

impl VolumeSource {
    /// The name of the volume that keeps the old data while a restore runs.
    #[must_use]
    pub fn safety_name(&self) -> String {
        format!("{}_{}-pre-restore", self.project(), self.volume())
    }
}

/// How long the restored stack may take to be healthy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patience(Duration);

impl Patience {
    /// Wait `length`.
    #[must_use]
    pub const fn new(length: Duration) -> Self {
        Self(length)
    }

    /// How long to wait.
    #[must_use]
    pub const fn length(self) -> Duration {
        self.0
    }
}

/// What Docker does for a restore, beside what a backup needs (stopping and starting a project).
pub trait RestoreDocker: BackupDocker {
    /// What the volume of `source` holds. A volume that does not exist is an error.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the volume is missing or cannot be looked at.
    fn content(
        &self,
        source: &VolumeSource,
    ) -> impl Future<Output = Result<Content, Reason>> + Send;

    /// Whether a safety volume of an earlier restore is still there.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Docker cannot be asked.
    fn holds_safety_copy(
        &self,
        source: &VolumeSource,
    ) -> impl Future<Output = Result<bool, Reason>> + Send;

    /// Check that the spool file is a readable tar archive.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when it is not.
    fn verify(&self, spool: &HostPath) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Copy the data of the volume into its safety volume.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the copy fails.
    fn keep_copy(&self, source: &VolumeSource) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Empty the volume and unpack the spool file into it.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when it fails, which can leave the volume half filled.
    fn fill(
        &self,
        source: &VolumeSource,
        spool: &HostPath,
    ) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Empty the volume and copy the safety volume back into it.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when it fails.
    fn put_back(&self, source: &VolumeSource) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Delete the safety volume.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when it cannot be deleted.
    fn drop_copy(&self, source: &VolumeSource) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Wait until every container of `project` runs, and is healthy where it has a health check.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when one stops, turns unhealthy or `patience` runs out.
    fn wait_healthy(
        &self,
        project: &ProjectName,
        patience: Patience,
    ) -> impl Future<Output = Result<(), Reason>> + Send;
}

/// A restore was refused before anything was touched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RestoreError {
    /// The stack is not on this host, does not declare `[backup]` or does not list the volume.
    #[error("the stack does not declare that volume under [backup]")]
    Undeclared,
    /// The archive is not one of the volume.
    #[error("the volume has no such archive")]
    NoArchive,
    /// A restore left its safety volume behind; the person decides what to do with it.
    #[error(
        "the safety volume `{0}` of an earlier restore is still there: check it, then remove it"
    )]
    SafetyKept(String),
    /// Something else is in the way.
    #[error("{0}")]
    Unavailable(String),
}

fn unavailable(reason: &impl std::fmt::Display) -> RestoreError {
    RestoreError::Unavailable(reason.to_string())
}

/// Whether the volume holds data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    /// Nothing is in it.
    Empty,
    /// It holds data, which a restore overwrites.
    Occupied,
}

/// The archives of a volume and what its volume holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    archives: Archives,
    content: Content,
}

impl Listing {
    /// The archives of the volume, newest first.
    #[must_use]
    pub const fn archives(&self) -> &Archives {
        &self.archives
    }

    /// What the volume holds.
    #[must_use]
    pub const fn content(&self) -> Content {
        self.content
    }
}

/// The stack and the volume a restore is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreTarget {
    stack: StackName,
    volume: VolumeName,
}

impl RestoreTarget {
    /// The volume `volume` of the stack `stack`.
    #[must_use]
    pub const fn new(stack: StackName, volume: VolumeName) -> Self {
        Self { stack, volume }
    }
}

/// A restore that was checked and may run once its archive is spooled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreTicket {
    source: VolumeSource,
    spool: HostPath,
    patience: Patience,
}

impl RestoreTicket {
    /// The file the plain archive is to be written to.
    #[must_use]
    pub const fn spool(&self) -> &HostPath {
        &self.spool
    }
}

/// How a restore ended; each says what state the stack and the volume are in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreVerdict {
    /// The volume holds the archive and the stack is healthy on it.
    Restored(Detail),
    /// The stack was not healthy on the archive and runs on the old data again.
    RolledBack(Detail),
    /// The restore failed.
    Failed(Detail),
}

fn said(text: &str) -> Detail {
    Detail::new(text)
}

/// What a restorer works through: Docker, the folder of archives and the time.
#[derive(Debug)]
pub struct RestorePorts<Docker, Store, Time> {
    docker: Docker,
    store: Store,
    time: Time,
}

impl<Docker, Store, Time> RestorePorts<Docker, Store, Time> {
    /// Volumes are driven with `docker`, archives are listed in `store` and the spool files are
    /// dated by `time`.
    #[must_use]
    pub const fn new(docker: Docker, store: Store, time: Time) -> Self {
        Self {
            docker,
            store,
            time,
        }
    }
}

/// Restores volumes of the stacks of one host.
#[derive(Debug)]
pub struct Restorer<Docker, Store, Time> {
    host: HostName,
    repository: Repository,
    ports: RestorePorts<Docker, Store, Time>,
}

impl<Docker, Store, Time> Restorer<Docker, Store, Time> {
    /// The restorer of `host`: it reads stacks through `repository` and works through `ports`.
    #[must_use]
    pub const fn new(
        host: HostName,
        repository: Repository,
        ports: RestorePorts<Docker, Store, Time>,
    ) -> Self {
        Self {
            host,
            repository,
            ports,
        }
    }
}

fn declared(outcome: &Outcome, host: &HostName, target: &RestoreTarget) -> Option<BackupPolicy> {
    let hosts = outcome.state().hosts().iter();
    let own = hosts.filter(|each| each.name() == host);
    let mut stacks = own.flat_map(|each| each.stacks().iter());
    let found = stacks.find(|each| each.name() == &target.stack);
    let active = found.filter(|each| each.policy().state() == StackState::Active);
    let policy = active.and_then(|each| each.policy().backup())?;
    let listed = policy.volumes().iter().any(|each| each == &target.volume);
    listed.then(|| policy.clone())
}

fn invalid(error: &ValueError) -> RestoreError {
    unavailable(error)
}

/// The volume, the folder of its archives and the archives in it.
struct Place {
    source: VolumeSource,
    folder: HostPath,
}

impl<Docker, Store, Time> Restorer<Docker, Store, Time>
where
    Docker: RestoreDocker + Sync,
    Store: Vault + Sync,
    Time: Calendar + Sync,
{
    fn place(&self, target: &RestoreTarget) -> Result<Place, RestoreError> {
        let outcome = self.repository.load();
        let policy = declared(&outcome, &self.host, target).ok_or(RestoreError::Undeclared)?;
        let project = ProjectName::for_stack(&target.stack).map_err(|error| invalid(&error))?;
        let folder = HostPath::new(format!("{}/{}", policy.destination(), target.stack));
        Ok(Place {
            source: VolumeSource::new(project, target.volume.clone()),
            folder: folder.map_err(|error| invalid(&error))?,
        })
    }

    async fn archives_of(&self, place: &Place) -> Result<Archives, RestoreError> {
        let all = self.ports.store.archives(&place.folder).await;
        let all = all.map_err(|reason| unavailable(&reason))?;
        let mut own: Vec<Archive> = all
            .iter()
            .filter(|each| each.volume() == place.source.volume())
            .cloned()
            .collect();
        own.sort_by_key(|each| std::cmp::Reverse(each.taken()));
        Ok(Archives::new(own))
    }

    /// The archives of the volume, newest first, and whether the volume holds data.
    ///
    /// # Errors
    ///
    /// Returns a [`RestoreError`] when the stack does not declare the volume, a safety volume of an
    /// earlier restore is still there, or the volume or the folder cannot be read.
    pub async fn listing(&self, target: &RestoreTarget) -> Result<Listing, RestoreError> {
        let place = self.place(target)?;
        self.require_no_safety_copy(&place.source).await?;
        let content = self.ports.docker.content(&place.source).await;
        Ok(Listing {
            archives: self.archives_of(&place).await?,
            content: content.map_err(|reason| unavailable(&reason))?,
        })
    }

    async fn require_no_safety_copy(&self, source: &VolumeSource) -> Result<(), RestoreError> {
        let kept = self.ports.docker.holds_safety_copy(source).await;
        let held = kept.map_err(|reason| unavailable(&reason))?;
        let free = (!held).then_some(());
        free.ok_or_else(|| RestoreError::SafetyKept(source.safety_name()))
    }

    /// The file of `archive` in the backup folder, when the volume has that archive.
    ///
    /// # Errors
    ///
    /// Returns a [`RestoreError`] when the stack does not declare the volume or there is no such
    /// archive.
    pub async fn archive_file(
        &self,
        target: &RestoreTarget,
        archive: &Archive,
    ) -> Result<HostPath, RestoreError> {
        let place = self.place(target)?;
        let found = self.archives_of(&place).await?;
        found
            .iter()
            .any(|each| each == archive)
            .then_some(())
            .ok_or(RestoreError::NoArchive)?;
        HostPath::new(format!("{}/{}", place.folder, archive.file_name()))
            .map_err(|error| invalid(&error))
    }

    /// Check that the volume can be restored and say where its plain archive is to be spooled.
    ///
    /// # Errors
    ///
    /// The same as [`Restorer::listing`].
    pub async fn ticket(
        &self,
        target: &RestoreTarget,
        patience: Patience,
    ) -> Result<RestoreTicket, RestoreError> {
        let place = self.place(target)?;
        self.require_no_safety_copy(&place.source).await?;
        let present = self.ports.docker.content(&place.source).await;
        present.map_err(|reason| unavailable(&reason))?;
        let moment = self.ports.time.now();
        let spool = HostPath::new(format!("{}/.restore-{moment}.tar", place.folder));
        Ok(RestoreTicket {
            source: place.source,
            spool: spool.map_err(|error| invalid(&error))?,
            patience,
        })
    }

    /// Restore the volume of `ticket` from its spooled archive.
    pub async fn restore(&self, ticket: &RestoreTicket) -> RestoreVerdict {
        run(&self.ports.docker, ticket).await
    }
}

const fn project_of(ticket: &RestoreTicket) -> &ProjectName {
    ticket.source.project()
}

fn failed(text: &str, reason: &Reason) -> String {
    format!("{text} ({reason})")
}

async fn run<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
) -> RestoreVerdict {
    match prepare(docker, ticket).await {
        Ok(()) => swap(docker, ticket).await,
        Err(verdict) => verdict,
    }
}

/// Everything that can fail before the volume is touched.
async fn prepare<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
) -> Result<(), RestoreVerdict> {
    verify(docker, ticket).await?;
    halt(docker, ticket).await?;
    keep(docker, ticket).await
}

async fn verify<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
) -> Result<(), RestoreVerdict> {
    let text = "the archive is not a readable tar archive, so nothing was changed";
    let read = docker.verify(&ticket.spool).await;
    read.map_err(|reason| RestoreVerdict::Failed(said(&failed(text, &reason))))
}

async fn halt<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
) -> Result<(), RestoreVerdict> {
    let Err(reason) = docker.stop(project_of(ticket)).await else {
        return Ok(());
    };
    let what = failed("the stack could not be stopped", &reason);
    let told = after_start(docker, ticket, what).await;
    Err(RestoreVerdict::Failed(said(&told)))
}

async fn keep<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
) -> Result<(), RestoreVerdict> {
    let Err(reason) = docker.keep_copy(&ticket.source).await else {
        return Ok(());
    };
    let text = "the old data could not be copied aside, so the volume is untouched";
    let told = after_start(docker, ticket, failed(text, &reason)).await;
    Err(RestoreVerdict::Failed(said(&told)))
}

/// Start the stack again after a failure that left the volume as it was, and say how that went.
async fn after_start<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
    what: String,
) -> String {
    match docker.start(project_of(ticket)).await {
        Ok(()) => format!("{what}: the stack was started again on its previous data"),
        Err(reason) => format!("{what}: starting the stack again failed ({reason})"),
    }
}

async fn swap<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
) -> RestoreVerdict {
    if let Err(verdict) = unpack(docker, ticket).await {
        return verdict;
    }
    match start_and_wait(docker, ticket).await {
        Ok(()) => finish(docker, ticket).await,
        Err(reason) => roll_back(docker, ticket, &reason).await,
    }
}

async fn unpack<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
) -> Result<(), RestoreVerdict> {
    let Err(reason) = docker.fill(&ticket.source, &ticket.spool).await else {
        return Ok(());
    };
    let what = failed("unpacking the archive failed", &reason);
    let told = put_back_then_start(docker, ticket, what).await;
    Err(RestoreVerdict::Failed(said(&told)))
}

async fn start_and_wait<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
) -> Result<(), Reason> {
    docker.start(project_of(ticket)).await?;
    docker
        .wait_healthy(project_of(ticket), ticket.patience)
        .await
}

/// The restored stack is healthy: delete the safety copy.
async fn finish<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
) -> RestoreVerdict {
    let name = ticket.source.safety_name();
    let text = match docker.drop_copy(&ticket.source).await {
        Ok(()) => "the archive is restored and the stack is healthy on it".to_owned(),
        Err(reason) => format!(
            "the archive is restored and the stack is healthy on it, but the safety volume \
`{name}` could not be removed ({reason}): remove it by hand"
        ),
    };
    RestoreVerdict::Restored(said(&text))
}

/// The old data goes back and the stack starts on it, after a failed unpack.
async fn put_back_then_start<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
    what: String,
) -> String {
    let name = ticket.source.safety_name();
    if let Err(reason) = docker.put_back(&ticket.source).await {
        return format!(
            "{what}: putting the old data back failed ({reason}); it is in the volume `{name}` and \
the stack is stopped"
        );
    }
    after_start(docker, ticket, format!("{what}: the old data was put back")).await
}

/// The stack is not healthy on the archive: stop it, put the old data back and start it again.
async fn roll_back<Docker: RestoreDocker + Sync>(
    docker: &Docker,
    ticket: &RestoreTicket,
    why: &Reason,
) -> RestoreVerdict {
    let name = ticket.source.safety_name();
    let stopped = docker.stop(project_of(ticket)).await;
    let back = match stopped {
        Ok(()) => docker.put_back(&ticket.source).await,
        Err(reason) => Err(reason),
    };
    if let Err(reason) = back {
        return RestoreVerdict::Failed(said(&format!(
            "the stack was not healthy on the archive ({why}) and the rollback failed ({reason}): \
the old data is in the volume `{name}`"
        )));
    }
    let what = failed("the stack was not healthy on the archive", why);
    match docker.start(project_of(ticket)).await {
        Ok(()) => RestoreVerdict::RolledBack(said(&format!(
            "{what}: the old data is back and the stack runs on it"
        ))),
        Err(reason) => RestoreVerdict::Failed(said(&format!(
            "{what}: the old data is back but starting the stack failed ({reason})"
        ))),
    }
}
