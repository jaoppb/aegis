//! The backup use case: copy the named volumes a stack declares into encrypted archives when they
//! are due, keep the newest of each, and say how the backups stand.
//!
//! A copy is made consistent by an optional command run in a service and an optional stop of the
//! stack's services; without either it is crash-consistent only. A failed copy restarts what it
//! stopped, discards the half-written archive and keeps the archives it already had.

use std::future::Future;

use aegis_domain::{
    Archive, Archives, BackupPolicy, BackupStatus, Detail, HostPath, Moment, PreCommand,
    ProjectName, Recipients, Snapshot, StackName, Stopping, ValueError, VolumeName,
};

use crate::source::Reason;

/// How long a failed backup waits before the next attempt, so a broken one does not stop and start
/// a stack every minute.
pub const RETRY_AFTER: std::time::Duration = std::time::Duration::from_mins(15);

/// The volume of a project that an archive is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeSource {
    project: ProjectName,
    volume: VolumeName,
}

impl VolumeSource {
    /// The volume `volume` of the compose project `project`.
    #[must_use]
    pub const fn new(project: ProjectName, volume: VolumeName) -> Self {
        Self { project, volume }
    }

    /// The compose project.
    #[must_use]
    pub const fn project(&self) -> &ProjectName {
        &self.project
    }

    /// The volume, by its name in the compose file.
    #[must_use]
    pub const fn volume(&self) -> &VolumeName {
        &self.volume
    }
}

/// One copy: a volume, the keys it is encrypted to and the file it is written to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveJob {
    source: VolumeSource,
    recipients: Recipients,
    output: HostPath,
}

impl ArchiveJob {
    /// Write `source`, encrypted to `recipients`, to the file `output`.
    #[must_use]
    pub const fn new(source: VolumeSource, recipients: Recipients, output: HostPath) -> Self {
        Self {
            source,
            recipients,
            output,
        }
    }

    /// What is copied.
    #[must_use]
    pub const fn source(&self) -> &VolumeSource {
        &self.source
    }

    /// The keys the archive is encrypted to.
    #[must_use]
    pub const fn recipients(&self) -> &Recipients {
        &self.recipients
    }

    /// The file the encrypted archive is written to.
    #[must_use]
    pub const fn output(&self) -> &HostPath {
        &self.output
    }
}

/// What Docker does for a backup: run a command in a service, stop and start the services of a
/// project, and copy a volume.
pub trait BackupDocker {
    /// Run the pre-command of a backup in a running service of `project`.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the command cannot run or exits with a failure.
    fn run_pre_command(
        &self,
        project: &ProjectName,
        command: &PreCommand,
    ) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Stop the services of `project`, keeping their containers and volumes.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Compose cannot be run or reports a failure.
    fn stop(&self, project: &ProjectName) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Start the services of `project` that were stopped.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when Compose cannot be run or reports a failure.
    fn start(&self, project: &ProjectName) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Write the volume of `job`, as an archive encrypted to its recipients, to its output file.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the volume is missing, the copy fails or it times out.
    fn archive(&self, job: &ArchiveJob) -> impl Future<Output = Result<(), Reason>> + Send;
}

/// The directory the archives of a stack live in.
pub trait Vault {
    /// The finished archives in `folder`, creating the folder when it is missing and deleting the
    /// half-written files an earlier run left.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the folder cannot be created or read.
    fn archives(&self, folder: &HostPath) -> impl Future<Output = Result<Archives, Reason>> + Send;

    /// Turn the half-written file of `archive` in `folder` into the finished archive.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the file cannot be renamed.
    fn publish(
        &self,
        folder: &HostPath,
        archive: &Archive,
    ) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Delete the half-written file of `archive` in `folder`; a missing file is a success.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the file cannot be deleted.
    fn abandon(
        &self,
        folder: &HostPath,
        archive: &Archive,
    ) -> impl Future<Output = Result<(), Reason>> + Send;

    /// Delete the finished archive in `folder`.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] when the file cannot be deleted.
    fn discard(
        &self,
        folder: &HostPath,
        archive: &Archive,
    ) -> impl Future<Output = Result<(), Reason>> + Send;
}

/// The time, so a use case never reads a clock.
pub trait Calendar {
    /// The current moment.
    fn now(&self) -> Moment;
}

/// The stack to back up and what its `[backup]` table says.
#[derive(Debug, Clone, Copy)]
pub struct Subject<'subject> {
    stack: &'subject StackName,
    policy: &'subject BackupPolicy,
    previous: Option<&'subject Failure>,
}

impl<'subject> Subject<'subject> {
    /// The stack `stack`, backed up as `policy` says.
    #[must_use]
    pub const fn new(stack: &'subject StackName, policy: &'subject BackupPolicy) -> Self {
        Self {
            stack,
            policy,
            previous: None,
        }
    }

    /// The same subject whose last attempt failed as `previous` says, when it did.
    #[must_use]
    pub const fn after(self, previous: Option<&'subject Failure>) -> Self {
        Self { previous, ..self }
    }

    /// The stack.
    #[must_use]
    pub const fn stack(&self) -> &StackName {
        self.stack
    }

    /// The policy.
    #[must_use]
    pub const fn policy(&self) -> &BackupPolicy {
        self.policy
    }

    /// `<destination>/<stack>`, where the archives of the stack go.
    ///
    /// # Errors
    ///
    /// Returns a [`ValueError`] when the path is not a valid host path.
    pub fn folder(&self) -> Result<HostPath, ValueError> {
        let destination = self.policy.destination();
        HostPath::new(format!("{destination}/{}", self.stack))
    }
}

/// When a backup failed and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    moment: Moment,
    detail: Detail,
}

impl Failure {
    /// The attempt at `moment` failed for `detail`.
    #[must_use]
    pub const fn new(moment: Moment, detail: Detail) -> Self {
        Self { moment, detail }
    }

    /// When the attempt was made.
    #[must_use]
    pub const fn moment(&self) -> Moment {
        self.moment
    }

    /// Why it failed.
    #[must_use]
    pub const fn detail(&self) -> &Detail {
        &self.detail
    }

    fn is_recent(&self, now: Moment) -> bool {
        now.since(self.moment) < RETRY_AFTER
    }
}

/// How a stack's backups stand after a visit, and the failure to remember for the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tended {
    status: BackupStatus,
    failure: Option<Failure>,
}

impl Tended {
    /// The standing of the backups.
    #[must_use]
    pub const fn status(&self) -> &BackupStatus {
        &self.status
    }

    /// The failure of the last attempt, when it failed.
    #[must_use]
    pub const fn failure(&self) -> Option<&Failure> {
        self.failure.as_ref()
    }
}

/// Backs up stacks through a Docker port, a vault and a calendar.
#[derive(Debug)]
pub struct Backups<Docker, Store, Time> {
    docker: Docker,
    store: Store,
    time: Time,
}

impl<Docker, Store, Time> Backups<Docker, Store, Time> {
    /// Backups made with `docker`, kept in `store` and dated by `time`.
    #[must_use]
    pub const fn new(docker: Docker, store: Store, time: Time) -> Self {
        Self {
            docker,
            store,
            time,
        }
    }
}

fn failed(step: &str, reason: &Reason) -> Reason {
    Reason::new(&format!("{step}: {reason}"))
}

fn detail(reason: &Reason) -> Detail {
    Detail::new(&reason.to_string())
}

fn invalid(error: &ValueError) -> Reason {
    Reason::new(error)
}

impl<Docker, Store, Time> Backups<Docker, Store, Time>
where
    Docker: BackupDocker + Sync,
    Store: Vault + Sync,
    Time: Calendar + Sync,
{
    /// The standing of `subject` when it is not backed up at all for `reason`, which is reported as
    /// its failure.
    #[must_use]
    pub fn refuse(&self, subject: &Subject<'_>, reason: &Reason) -> Tended {
        broken(subject, reason, self.time.now())
    }

    async fn visit(&self, subject: &Subject<'_>, moment: Moment) -> Result<Tended, Reason> {
        let folder = subject.folder().map_err(|error| invalid(&error))?;
        let visit = Visit {
            ports: Ports {
                docker: &self.docker,
                store: &self.store,
            },
            place: Place {
                subject: *subject,
                folder,
            },
            moment,
        };
        tend_visit(&visit).await
    }

    /// Back `subject` up when a volume is due and the last attempt did not fail a moment ago, then
    /// say how its backups stand.
    pub async fn tend(&self, subject: &Subject<'_>) -> Tended {
        let moment = self.time.now();
        let outcome = self.visit(subject, moment).await;
        outcome.unwrap_or_else(|reason| broken(subject, &reason, moment))
    }
}

/// The ports a visit works through.
struct Ports<'ports, Docker, Store> {
    docker: &'ports Docker,
    store: &'ports Store,
}

/// The stack of a visit and the folder its archives are in.
struct Place<'place> {
    subject: Subject<'place>,
    folder: HostPath,
}

/// One visit to one stack.
struct Visit<'visit, Docker, Store> {
    ports: Ports<'visit, Docker, Store>,
    place: Place<'visit>,
    moment: Moment,
}

async fn tend_visit<Docker: BackupDocker + Sync, Store: Vault + Sync>(
    visit: &Visit<'_, Docker, Store>,
) -> Result<Tended, Reason> {
    let subject = &visit.place.subject;
    let previous = subject.previous;
    let archives = visit.ports.store.archives(&visit.place.folder).await?;
    let snapshot = Snapshot::new(archives, visit.moment);
    let waiting = previous.is_some_and(|failure| failure.is_recent(visit.moment));
    if waiting || !subject.policy.is_due(&snapshot) {
        return Ok(standing(subject, &snapshot, previous.cloned()));
    }
    match copy(visit).await {
        Ok(()) => settled(visit).await,
        Err(reason) => {
            let failure = Failure::new(visit.moment, detail(&reason));
            Ok(standing(subject, &snapshot, Some(failure)))
        }
    }
}

/// A visit that could not even read the backup directory.
fn broken(subject: &Subject<'_>, reason: &Reason, moment: Moment) -> Tended {
    let snapshot = Snapshot::new(Archives::default(), moment);
    let failure = Failure::new(moment, detail(reason));
    standing(subject, &snapshot, Some(failure))
}

/// The copy of every volume, with the stack stopped for it when the policy says so. A stack that
/// was stopped is always started again.
async fn copy<Docker: BackupDocker + Sync, Store: Vault + Sync>(
    visit: &Visit<'_, Docker, Store>,
) -> Result<(), Reason> {
    let subject = &visit.place.subject;
    let project = ProjectName::for_stack(subject.stack).map_err(|error| invalid(&error))?;
    pre_command(visit, &project).await?;
    if subject.policy.consistency().stops() == Stopping::Never {
        return copy_volumes(visit, &project).await;
    }
    let halted = visit.ports.docker.stop(&project).await;
    let copied = match halted {
        Ok(()) => copy_volumes(visit, &project).await,
        Err(reason) => Err(failed("stopping the stack", &reason)),
    };
    let started = visit.ports.docker.start(&project).await;
    copied?;
    started.map_err(|reason| failed("starting the stack", &reason))
}

async fn pre_command<Docker: BackupDocker + Sync, Store: Sync>(
    visit: &Visit<'_, Docker, Store>,
    project: &ProjectName,
) -> Result<(), Reason> {
    let consistency = visit.place.subject.policy.consistency();
    let Some(command) = consistency.pre_command() else {
        return Ok(());
    };
    let ran = visit.ports.docker.run_pre_command(project, command).await;
    ran.map_err(|reason| failed("pre-command", &reason))
}

async fn copy_volumes<Docker: BackupDocker + Sync, Store: Vault + Sync>(
    visit: &Visit<'_, Docker, Store>,
    project: &ProjectName,
) -> Result<(), Reason> {
    for volume in visit.place.subject.policy.volumes() {
        let source = VolumeSource::new(project.clone(), volume.clone());
        copy_volume(visit, source).await?;
    }
    Ok(())
}

async fn copy_volume<Docker: BackupDocker + Sync, Store: Vault + Sync>(
    visit: &Visit<'_, Docker, Store>,
    source: VolumeSource,
) -> Result<(), Reason> {
    let folder = &visit.place.folder;
    let archive = Archive::new(source.volume().clone(), visit.moment);
    let output = HostPath::new(format!("{folder}/{}", archive.partial_name()))
        .map_err(|error| invalid(&error))?;
    let recipients = visit.place.subject.policy.recipients().clone();
    let job = ArchiveJob::new(source, recipients, output);
    let copied = visit.ports.docker.archive(&job).await;
    let published = match copied {
        Ok(()) => visit.ports.store.publish(folder, &archive).await,
        Err(reason) => Err(failed(&format!("copying `{}`", archive.volume()), &reason)),
    };
    if published.is_err() {
        visit.ports.store.abandon(folder, &archive).await.ok();
    }
    published
}

/// After a good copy: delete the archives beyond the retention, then read the directory again.
async fn settled<Docker: BackupDocker + Sync, Store: Vault + Sync>(
    visit: &Visit<'_, Docker, Store>,
) -> Result<Tended, Reason> {
    let folder = &visit.place.folder;
    let listed = visit.ports.store.archives(folder).await?;
    for surplus in surplus_of(&visit.place.subject, &listed) {
        let gone = visit.ports.store.discard(folder, &surplus).await;
        gone.map_err(|reason| failed("retention", &reason))?;
    }
    let kept = Snapshot::new(visit.ports.store.archives(folder).await?, visit.moment);
    Ok(standing(&visit.place.subject, &kept, None))
}

/// The archives beyond the retention, of every volume of the stack.
fn surplus_of(subject: &Subject<'_>, listed: &Archives) -> Vec<Archive> {
    let keep = subject.policy.schedule().keep();
    let volumes = subject.policy.volumes().iter();
    volumes
        .flat_map(|volume| listed.surplus(volume, keep))
        .collect()
}

fn standing(subject: &Subject<'_>, snapshot: &Snapshot, failure: Option<Failure>) -> Tended {
    let shown = failure.as_ref().map(|each| each.detail().clone());
    Tended {
        status: subject.policy.standing(snapshot, shown),
        failure,
    }
}
