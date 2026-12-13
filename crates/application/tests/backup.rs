//! Behaviour of the backup use case through its ports, with in-memory fakes.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use aegis_application::{
    ArchiveJob, BackupDocker, Backups, Calendar, DirEntry, Duty, EncryptionCheck, EntryKind,
    EntryName, Failure, ParseError, RETRY_AFTER, Reason, RepoSource, Repository, SourceError,
    StackParser, Subject, Vault,
};
use aegis_domain::{
    Archive, Archives, ArgWord, Argv, BackupPolicy, ComposeSummary, Consistency, Detail, HostName,
    HostPath, ImagePins, Interval, Keep, Moment, PreCommand, ProjectName, Punctuality, Recipient,
    Recipients, RepoPath, Schedule, ServiceName, Services, StackName, StackPolicy, Stopping,
    VolumeName, VolumeNames, Volumes,
};

/// The files of the backup folder and the calls Docker received, in order.
#[cfg(test)]
#[derive(Default)]
struct World {
    files: BTreeSet<String>,
    calls: Vec<String>,
    jobs: Vec<ArchiveJob>,
    failing: BTreeSet<&'static str>,
}

#[cfg(test)]
type Shared = Arc<Mutex<World>>;

#[cfg(test)]
struct FakeDocker(Shared);

#[cfg(test)]
fn file_name(job: &ArchiveJob) -> String {
    job.output().as_str().rsplit('/').next().unwrap().to_owned()
}

#[cfg(test)]
impl FakeDocker {
    fn is_broken(&self, call: &str) -> bool {
        let mut world = self.0.lock().unwrap();
        world.calls.push(call.to_owned());
        let name = call.split(' ').next().unwrap_or_default();
        let broken = world.failing.contains(name);
        drop(world);
        broken
    }

    fn note(&self, call: &str) -> Result<(), Reason> {
        let name = call.split(' ').next().unwrap_or_default();
        let broken = self.is_broken(call);
        (!broken)
            .then_some(())
            .ok_or_else(|| Reason::new(&format!("{name} exploded")))
    }

    fn keep(&self, job: &ArchiveJob) {
        let mut world = self.0.lock().unwrap();
        world.jobs.push(job.clone());
        world.files.insert(file_name(job));
    }

    fn record(&self, job: &ArchiveJob) -> Result<(), Reason> {
        self.keep(job);
        self.note(&format!("archive {}", job.source().volume()))
    }
}

#[cfg(test)]
impl BackupDocker for FakeDocker {
    fn run_pre_command(
        &self,
        _project: &ProjectName,
        _command: &PreCommand,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.note("pre"))
    }

    fn stop(&self, project: &ProjectName) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.note(&format!("stop {project}")))
    }

    fn start(&self, project: &ProjectName) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.note(&format!("start {project}")))
    }

    fn archive(&self, job: &ArchiveJob) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.record(job))
    }
}

#[cfg(test)]
struct FakeVault(Shared);

#[cfg(test)]
impl FakeVault {
    fn swap(&self, gone: &str, added: Option<String>) {
        let mut world = self.0.lock().unwrap();
        world.files.remove(gone);
        world.files.extend(added);
    }
}

#[cfg(test)]
impl Vault for FakeVault {
    fn archives(
        &self,
        _folder: &HostPath,
    ) -> impl Future<Output = Result<Archives, Reason>> + Send {
        let world = self.0.lock().unwrap();
        let found: Archives = world
            .files
            .iter()
            .filter_map(|file| Archive::parse(file))
            .collect();
        drop(world);
        std::future::ready(Ok(found))
    }

    fn publish(
        &self,
        _folder: &HostPath,
        archive: &Archive,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        self.swap(&archive.partial_name(), Some(archive.file_name()));
        std::future::ready(Ok(()))
    }

    fn abandon(
        &self,
        _folder: &HostPath,
        archive: &Archive,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        self.swap(&archive.partial_name(), None);
        std::future::ready(Ok(()))
    }

    fn discard(
        &self,
        _folder: &HostPath,
        archive: &Archive,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        self.swap(&archive.file_name(), None);
        std::future::ready(Ok(()))
    }
}

#[cfg(test)]
struct FakeCalendar(Arc<AtomicU64>);

#[cfg(test)]
impl Calendar for FakeCalendar {
    fn now(&self) -> Moment {
        Moment::from_seconds(self.0.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
struct Harness {
    world: Shared,
    clock: Arc<AtomicU64>,
    backups: Backups<FakeDocker, FakeVault, FakeCalendar>,
}

#[cfg(test)]
fn harness(now: u64, files: &[&str]) -> Harness {
    let world = Arc::new(Mutex::new(World::default()));
    world
        .lock()
        .unwrap()
        .files
        .extend(files.iter().map(|file| (*file).to_owned()));
    let clock = Arc::new(AtomicU64::new(now));
    let backups = Backups::new(
        FakeDocker(Arc::clone(&world)),
        FakeVault(Arc::clone(&world)),
        FakeCalendar(Arc::clone(&clock)),
    );
    Harness {
        world,
        clock,
        backups,
    }
}

#[cfg(test)]
fn policy(volumes: &[&str], keep: usize) -> BackupPolicy {
    let schedule = Schedule::new(Interval::parse("1h").unwrap(), Keep::new(keep).unwrap());
    let recipients = Recipients::new(vec![Recipient::new("age1hostkey").unwrap()]);
    let names = volumes.iter().map(|name| VolumeName::new(*name).unwrap());
    BackupPolicy::new(HostPath::new("/srv/backup").unwrap(), schedule, recipients)
        .backing_up(VolumeNames::new(names.collect()))
}

#[cfg(test)]
fn stopping(policy: BackupPolicy) -> BackupPolicy {
    let consistency = Consistency::default().stopping(Stopping::Briefly);
    policy.with_consistency(consistency)
}

#[cfg(test)]
fn running_first(policy: BackupPolicy) -> BackupPolicy {
    let argv = Argv::new(vec![ArgWord::new("sqlite3").unwrap()]);
    let pre = PreCommand::new(ServiceName::new("web").unwrap(), argv);
    policy.with_consistency(Consistency::default().running(pre))
}

#[cfg(test)]
fn stack() -> StackName {
    StackName::new("vault").unwrap()
}

#[cfg(test)]
fn calls(harness: &Harness) -> Vec<String> {
    harness.world.lock().unwrap().calls.clone()
}

#[cfg(test)]
fn files(harness: &Harness) -> Vec<String> {
    harness
        .world
        .lock()
        .unwrap()
        .files
        .iter()
        .cloned()
        .collect()
}

#[cfg(test)]
fn fail(harness: &Harness, what: &'static str) {
    harness.world.lock().unwrap().failing.insert(what);
}

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
async fn tend(
    harness: &Harness,
    policy: &BackupPolicy,
    previous: Option<&Failure>,
) -> aegis_application::Tended {
    let name = stack();
    let subject = Subject::new(&name, policy).after(previous);
    harness.backups.tend(&subject).await
}

#[test]
fn a_stack_without_archives_is_backed_up_volume_by_volume() {
    let world = harness(5000, &[]);
    let done = block_on(tend(&world, &policy(&["data", "db"], 3), None));
    assert_eq!(calls(&world), ["archive data", "archive db"]);
    assert_eq!(files(&world), ["data-5000.tar.age", "db-5000.tar.age"]);
    assert_eq!(
        done.status().last_success(),
        Some(Moment::from_seconds(5000))
    );
    assert!(done.status().failure().is_none());
    assert!(done.failure().is_none());
}

#[test]
fn the_copy_is_encrypted_to_the_recipients_into_a_partial_file_of_the_stack_folder() {
    let world = harness(5000, &[]);
    block_on(tend(&world, &policy(&["data"], 3), None));
    let jobs = world.world.lock().unwrap().jobs.clone();
    let job = jobs.first().unwrap();
    assert_eq!(
        job.output().as_str(),
        "/srv/backup/vault/data-5000.tar.age.partial"
    );
    assert_eq!(job.recipients().len(), 1);
    assert_eq!(job.source().project().as_str(), "aegis-vault");
}

#[test]
fn nothing_runs_while_the_newest_archive_is_younger_than_the_interval() {
    let world = harness(4000, &["data-1000.tar.age"]);
    let done = block_on(tend(&world, &policy(&["data"], 3), None));
    assert_eq!(calls(&world), Vec::<String>::new());
    assert_eq!(
        done.status().last_success(),
        Some(Moment::from_seconds(1000))
    );
}

#[test]
fn a_stack_that_stops_for_the_copy_is_started_again() {
    let world = harness(9000, &["data-1000.tar.age"]);
    block_on(tend(&world, &stopping(policy(&["data"], 3)), None));
    assert_eq!(
        calls(&world),
        ["stop aegis-vault", "archive data", "start aegis-vault"]
    );
}

#[test]
fn the_pre_command_runs_before_the_copy() {
    let world = harness(9000, &[]);
    block_on(tend(&world, &running_first(policy(&["data"], 3)), None));
    assert_eq!(calls(&world), ["pre", "archive data"]);
}

#[test]
fn a_failing_pre_command_copies_nothing_and_is_reported() {
    let world = harness(9000, &["data-1000.tar.age"]);
    fail(&world, "pre");
    let done = block_on(tend(&world, &running_first(policy(&["data"], 3)), None));
    assert_eq!(calls(&world), ["pre"]);
    assert_eq!(files(&world), ["data-1000.tar.age"]);
    let reason = done.status().failure().unwrap().as_str();
    assert!(reason.contains("pre-command"), "{reason}");
    assert!(done.failure().is_some());
}

#[test]
fn a_failed_copy_starts_the_stack_again_leaves_no_partial_file_and_keeps_old_archives() {
    let world = harness(9000, &["data-1000.tar.age", "data-2000.tar.age"]);
    fail(&world, "archive");
    let done = block_on(tend(&world, &stopping(policy(&["data"], 1)), None));
    assert_eq!(
        calls(&world),
        ["stop aegis-vault", "archive data", "start aegis-vault"]
    );
    assert_eq!(files(&world), ["data-1000.tar.age", "data-2000.tar.age"]);
    assert!(
        done.status()
            .failure()
            .unwrap()
            .as_str()
            .contains("copying `data`")
    );
}

#[test]
fn a_failed_stop_still_tries_to_start_the_stack() {
    let world = harness(9000, &[]);
    fail(&world, "stop");
    let done = block_on(tend(&world, &stopping(policy(&["data"], 3)), None));
    assert_eq!(calls(&world), ["stop aegis-vault", "start aegis-vault"]);
    assert!(
        done.status()
            .failure()
            .unwrap()
            .as_str()
            .contains("stopping the stack")
    );
}

#[test]
fn retention_keeps_the_newest_archives_after_a_good_copy() {
    let old = [
        "data-1000.tar.age",
        "data-2000.tar.age",
        "data-3000.tar.age",
    ];
    let world = harness(9000, &old);
    block_on(tend(&world, &policy(&["data"], 2), None));
    assert_eq!(files(&world), ["data-3000.tar.age", "data-9000.tar.age"]);
}

#[test]
fn retention_never_runs_after_a_failed_copy() {
    let old = [
        "data-1000.tar.age",
        "data-2000.tar.age",
        "data-3000.tar.age",
    ];
    let world = harness(9000, &old);
    fail(&world, "archive");
    block_on(tend(&world, &policy(&["data"], 1), None));
    assert_eq!(files(&world), old);
}

#[test]
fn a_recent_failure_delays_the_next_attempt() {
    let world = harness(9000, &[]);
    let failure = Failure::new(Moment::from_seconds(9000 - 60), Detail::new("disk full"));
    let done = block_on(tend(&world, &policy(&["data"], 3), Some(&failure)));
    assert_eq!(calls(&world), Vec::<String>::new());
    assert_eq!(done.status().failure().unwrap().as_str(), "disk full");
}

#[test]
fn an_old_failure_is_retried_and_a_success_clears_it() {
    let world = harness(100_000, &[]);
    let when = 100_000 - RETRY_AFTER.as_secs();
    let failure = Failure::new(Moment::from_seconds(when), Detail::new("disk full"));
    let done = block_on(tend(&world, &policy(&["data"], 3), Some(&failure)));
    assert_eq!(calls(&world), ["archive data"]);
    assert!(done.status().failure().is_none());
    assert!(done.failure().is_none());
}

#[test]
fn backups_older_than_two_intervals_are_overdue() {
    let world = harness(1000 + 7201, &["data-1000.tar.age"]);
    fail(&world, "archive");
    let done = block_on(tend(&world, &policy(&["data"], 3), None));
    assert_eq!(done.status().punctuality(), Punctuality::Overdue);
    world.clock.store(1000 + 7100, Ordering::SeqCst);
    let fresh = block_on(tend(&world, &policy(&["data"], 3), None));
    assert_eq!(fresh.status().punctuality(), Punctuality::OnTime);
}

#[cfg(test)]
struct MemoryRepo(Vec<(&'static str, &'static str)>);

#[cfg(test)]
impl RepoSource for MemoryRepo {
    fn contains(&self, path: &RepoPath) -> Result<bool, SourceError> {
        let prefix = format!("{path}/");
        let found = self
            .0
            .iter()
            .any(|(key, _)| *key == path.as_str() || key.starts_with(&prefix));
        Ok(found)
    }

    fn list_dir(&self, path: &RepoPath) -> Result<Vec<DirEntry>, SourceError> {
        let prefix = format!("{path}/");
        let rests = self
            .0
            .iter()
            .filter_map(|(key, _)| key.strip_prefix(&prefix));
        let entries: BTreeMap<String, EntryKind> = rests.map(entry_of).collect();
        let entries = entries.into_iter();
        Ok(entries
            .map(|(name, kind)| DirEntry::new(EntryName::new(name), kind))
            .collect())
    }

    fn read_file(&self, path: &RepoPath) -> Result<String, SourceError> {
        let missing = || SourceError::new(path.clone(), Reason::new(&"not found"));
        let found = self.0.iter().find(|(key, _)| *key == path.as_str());
        found
            .map(|(_, text)| (*text).to_owned())
            .ok_or_else(missing)
    }
}

#[cfg(test)]
fn entry_of(rest: &str) -> (String, EntryKind) {
    rest.split_once('/').map_or_else(
        || (rest.to_owned(), EntryKind::Other),
        |(head, _)| (head.to_owned(), EntryKind::Directory),
    )
}

#[cfg(test)]
fn data_compose() -> ComposeSummary {
    let data = VolumeName::new("data").unwrap();
    ComposeSummary::new(Services::default(), Volumes::new(vec![data]))
}

#[cfg(test)]
fn inside_policy() -> StackPolicy {
    let schedule = Schedule::new(Interval::parse("1h").unwrap(), Keep::new(1).unwrap());
    let keys = Recipients::new(vec![Recipient::new("age1abc").unwrap()]);
    let destination = HostPath::new("/checkout/backups").unwrap();
    let names = VolumeNames::new(vec![VolumeName::new("data").unwrap()]);
    let backup = BackupPolicy::new(destination, schedule, keys).backing_up(names);
    StackPolicy::default().with_backup(backup)
}

#[cfg(test)]
fn declared_policy() -> StackPolicy {
    StackPolicy::default().with_backup(policy(&["data"], 2))
}

#[cfg(test)]
struct Declares;

#[cfg(test)]
impl StackParser for Declares {
    fn parse_compose(&self, _text: &str) -> Result<ComposeSummary, ParseError> {
        Ok(data_compose())
    }

    fn parse_policy(&self, text: &str) -> Result<StackPolicy, ParseError> {
        match text {
            "inside" => Ok(inside_policy()),
            "backup" => Ok(declared_policy()),
            _ => Ok(StackPolicy::default()),
        }
    }

    fn parse_fleet(&self, _text: &str) -> Result<ImagePins, ParseError> {
        Ok(ImagePins::none())
    }
}

#[cfg(test)]
struct Anything;

#[cfg(test)]
impl EncryptionCheck for Anything {
    fn is_encrypted(&self, _file: &RepoPath, _text: &str) -> bool {
        true
    }
}

#[cfg(test)]
fn duty(
    world: &Harness,
    files: Vec<(&'static str, &'static str)>,
) -> Duty<FakeDocker, FakeVault, FakeCalendar> {
    let repository = Repository::new(MemoryRepo(files), Declares, Anything);
    let backups = Backups::new(
        FakeDocker(Arc::clone(&world.world)),
        FakeVault(Arc::clone(&world.world)),
        FakeCalendar(Arc::clone(&world.clock)),
    );
    Duty::new(HostName::new("box").unwrap(), backups, repository)
}

#[cfg(test)]
const LAYOUT: [(&str, &str); 5] = [
    ("hosts/box/vault/compose.yaml", "x"),
    ("hosts/box/vault/aegis.toml", "backup"),
    ("hosts/box/plain/compose.yaml", "x"),
    ("hosts/other/web/compose.yaml", "x"),
    ("hosts/other/web/aegis.toml", "backup"),
];

#[test]
fn the_duty_backs_up_only_the_stacks_of_its_host_that_declare_backups() {
    let world = harness(5000, &[]);
    let round =
        block_on(duty(&world, LAYOUT.to_vec()).tend(&aegis_application::Failures::default()));
    assert_eq!(calls(&world), ["archive data"]);
    let directory = RepoPath::new("hosts/box/vault").unwrap();
    let status = round.backups().for_directory(&directory).unwrap();
    assert_eq!(status.last_success(), Some(Moment::from_seconds(5000)));
    assert!(
        round
            .backups()
            .for_directory(&RepoPath::new("hosts/box/plain").unwrap())
            .is_none()
    );
    assert!(
        round
            .backups()
            .for_directory(&RepoPath::new("hosts/other/web").unwrap())
            .is_none()
    );
}

#[test]
fn the_duty_remembers_a_failure_for_the_next_round_and_waits_before_retrying() {
    let world = harness(5000, &[]);
    fail(&world, "archive");
    let duty = duty(&world, LAYOUT.to_vec());
    let first = block_on(duty.tend(&aegis_application::Failures::default()));
    let directory = RepoPath::new("hosts/box/vault").unwrap();
    assert!(
        first
            .backups()
            .for_directory(&directory)
            .unwrap()
            .failure()
            .is_some()
    );
    world.clock.store(5060, Ordering::SeqCst);
    let second = block_on(duty.tend(first.failures()));
    assert_eq!(calls(&world).len(), 1, "no retry after a minute");
    assert_eq!(second.failures(), first.failures());
}

#[test]
fn a_destination_inside_the_checkout_is_refused_and_nothing_is_copied() {
    let world = harness(5000, &[]);
    let files = vec![
        ("hosts/box/vault/compose.yaml", "x"),
        ("hosts/box/vault/aegis.toml", "inside"),
    ];
    let checkout = HostPath::new("/checkout").unwrap();
    let duty = duty(&world, files).keeping_out_of(checkout);
    let round = block_on(duty.tend(&aegis_application::Failures::default()));
    assert_eq!(calls(&world), Vec::<String>::new());
    let directory = RepoPath::new("hosts/box/vault").unwrap();
    let reason = round
        .backups()
        .for_directory(&directory)
        .unwrap()
        .failure()
        .unwrap()
        .as_str();
    assert!(
        reason.contains("inside the repository checkout"),
        "{reason}"
    );
}
