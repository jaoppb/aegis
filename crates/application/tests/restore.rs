//! Behaviour of the restore use case through its ports, with in-memory fakes: the order of the
//! calls, and what state the volume and the stack are left in when a step fails.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::{Arc, Mutex};

use aegis_application::{
    ArchiveJob, BackupDocker, Calendar, Content, DirEntry, EncryptionCheck, EntryKind, EntryName,
    ParseError, Patience, Reason, RepoSource, Repository, RestoreDocker, RestoreError,
    RestorePorts, RestoreTarget, RestoreVerdict, Restorer, SourceError, StackParser, Vault,
    VolumeSource,
};
use aegis_domain::{
    Archive, Archives, BackupPolicy, ComposeSummary, HostName, HostPath, ImagePins, Interval, Keep,
    Moment, PreCommand, ProjectName, Recipient, Recipients, RepoPath, Schedule, Services,
    StackName, StackPolicy, VolumeName, VolumeNames, Volumes,
};

/// What the fake Docker holds and was asked.
#[cfg(test)]
#[derive(Default)]
struct World {
    live: String,
    safety: Option<String>,
    calls: Vec<String>,
    failing: BTreeSet<&'static str>,
}

#[cfg(test)]
type Shared = Arc<Mutex<World>>;

#[cfg(test)]
struct FakeDocker(Shared);

#[cfg(test)]
fn exploded(call: &str) -> Reason {
    Reason::new(&format!("{call} exploded"))
}

#[cfg(test)]
const fn nothing(_world: &mut World) {}

#[cfg(test)]
const fn content_of(world: &World) -> Content {
    if world.live.is_empty() {
        return Content::Empty;
    }
    Content::Occupied
}

#[cfg(test)]
fn copy_aside(world: &mut World) {
    world.safety = Some(world.live.clone());
}

#[cfg(test)]
fn unpack(world: &mut World) {
    "archive".clone_into(&mut world.live);
}

#[cfg(test)]
fn bring_back(world: &mut World) {
    world.live = world.safety.clone().unwrap_or_default();
}

#[cfg(test)]
fn forget_copy(world: &mut World) {
    world.safety = None;
}

#[cfg(test)]
impl FakeDocker {
    fn step(&self, call: &str, change: fn(&mut World)) -> Result<(), Reason> {
        let mut world = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        world.calls.push(call.to_owned());
        let working = !world.failing.contains(call);
        let outcome = working.then_some(()).ok_or_else(|| exploded(call));
        let done = outcome.inspect(|()| change(&mut world));
        drop(world);
        done
    }
}

#[cfg(test)]
impl BackupDocker for FakeDocker {
    fn run_pre_command(
        &self,
        _project: &ProjectName,
        _command: &PreCommand,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(Ok(()))
    }

    fn stop(&self, _project: &ProjectName) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.step("stop", nothing))
    }

    fn start(&self, _project: &ProjectName) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.step("start", nothing))
    }

    fn archive(&self, _job: &ArchiveJob) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(Ok(()))
    }
}

#[cfg(test)]
impl RestoreDocker for FakeDocker {
    fn content(
        &self,
        _source: &VolumeSource,
    ) -> impl Future<Output = Result<Content, Reason>> + Send {
        let content = content_of(&self.0.lock().unwrap());
        std::future::ready(Ok(content))
    }

    fn holds_safety_copy(
        &self,
        _source: &VolumeSource,
    ) -> impl Future<Output = Result<bool, Reason>> + Send {
        let held = self.0.lock().unwrap().safety.is_some();
        std::future::ready(Ok(held))
    }

    fn verify(&self, _spool: &HostPath) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.step("verify", nothing))
    }

    fn keep_copy(&self, _source: &VolumeSource) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.step("keep_copy", copy_aside))
    }

    fn fill(
        &self,
        _source: &VolumeSource,
        _spool: &HostPath,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.step("fill", unpack))
    }

    fn put_back(&self, _source: &VolumeSource) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.step("put_back", bring_back))
    }

    fn drop_copy(&self, _source: &VolumeSource) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.step("drop_copy", forget_copy))
    }

    fn wait_healthy(
        &self,
        _project: &ProjectName,
        _patience: Patience,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(self.step("wait_healthy", nothing))
    }
}

#[cfg(test)]
struct FakeVault(Vec<&'static str>);

#[cfg(test)]
impl Vault for FakeVault {
    fn archives(
        &self,
        _folder: &HostPath,
    ) -> impl Future<Output = Result<Archives, Reason>> + Send {
        let found: Archives = self
            .0
            .iter()
            .filter_map(|file| Archive::parse(file))
            .collect();
        std::future::ready(Ok(found))
    }

    fn publish(
        &self,
        _folder: &HostPath,
        _archive: &Archive,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(Ok(()))
    }

    fn abandon(
        &self,
        _folder: &HostPath,
        _archive: &Archive,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(Ok(()))
    }

    fn discard(
        &self,
        _folder: &HostPath,
        _archive: &Archive,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        std::future::ready(Ok(()))
    }
}

#[cfg(test)]
struct Noon;

#[cfg(test)]
impl Calendar for Noon {
    fn now(&self) -> Moment {
        Moment::from_seconds(5000)
    }
}

#[cfg(test)]
#[cfg(test)]
struct MemoryRepo(Vec<(&'static str, &'static str)>);

#[cfg(test)]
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
fn declared_policy() -> StackPolicy {
    let schedule = Schedule::new(Interval::parse("1h").unwrap(), Keep::new(2).unwrap());
    let keys = Recipients::new(vec![Recipient::new("age1hostkey").unwrap()]);
    let names = VolumeNames::new(vec![VolumeName::new("data").unwrap()]);
    let destination = HostPath::new("/srv/backup").unwrap();
    let backup = BackupPolicy::new(destination, schedule, keys).backing_up(names);
    StackPolicy::default().with_backup(backup)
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
const LAYOUT: [(&str, &str); 4] = [
    ("hosts/box/vault/compose.yaml", "x"),
    ("hosts/box/vault/aegis.toml", "backup"),
    ("hosts/box/plain/compose.yaml", "x"),
    ("hosts/other/web/aegis.toml", "backup"),
];

#[cfg(test)]
type Harness = (Shared, Restorer<FakeDocker, FakeVault, Noon>);

#[cfg(test)]
fn harness(live: &str) -> Harness {
    let world = Arc::new(Mutex::new(World {
        live: live.to_owned(),
        ..World::default()
    }));
    let repository = Repository::new(MemoryRepo(LAYOUT.to_vec()), Declares, Anything);
    let vault = FakeVault(vec![
        "data-1000.tar.age",
        "data-3000.tar.age",
        "db-9000.tar.age",
    ]);
    let docker = FakeDocker(Arc::clone(&world));
    let host = HostName::new("box").unwrap();
    let restorer = Restorer::new(host, repository, RestorePorts::new(docker, vault, Noon));
    (world, restorer)
}

#[cfg(test)]
fn target(stack: &str, volume: &str) -> RestoreTarget {
    RestoreTarget::new(
        StackName::new(stack).unwrap(),
        VolumeName::new(volume).unwrap(),
    )
}

#[cfg(test)]
const fn patience() -> Patience {
    Patience::new(std::time::Duration::from_secs(60))
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn run(harness: &Harness) -> RestoreVerdict {
    let ticket = block_on(harness.1.ticket(&target("vault", "data"), patience())).unwrap();
    block_on(harness.1.restore(&ticket))
}

#[cfg(test)]
fn fail(harness: &Harness, call: &'static str) {
    harness.0.lock().unwrap().failing.insert(call);
}

#[cfg(test)]
fn calls(harness: &Harness) -> Vec<String> {
    harness.0.lock().unwrap().calls.clone()
}

#[cfg(test)]
fn live(harness: &Harness) -> String {
    harness.0.lock().unwrap().live.clone()
}

#[cfg(test)]
fn detail(verdict: &RestoreVerdict) -> String {
    match verdict {
        RestoreVerdict::Restored(text)
        | RestoreVerdict::RolledBack(text)
        | RestoreVerdict::Failed(text) => text.as_str().to_owned(),
    }
}

#[test]
fn a_restore_checks_the_archive_swaps_the_data_and_drops_the_safety_copy_once_healthy() {
    let world = harness("old");
    let verdict = run(&world);
    assert!(
        matches!(verdict, RestoreVerdict::Restored(_)),
        "{verdict:?}"
    );
    assert_eq!(
        calls(&world),
        [
            "verify",
            "stop",
            "keep_copy",
            "fill",
            "start",
            "wait_healthy",
            "drop_copy"
        ]
    );
    assert_eq!(live(&world), "archive");
    assert!(world.0.lock().unwrap().safety.is_none());
}

#[test]
fn an_unreadable_archive_changes_nothing_and_does_not_even_stop_the_stack() {
    let world = harness("old");
    fail(&world, "verify");
    let verdict = run(&world);
    assert!(matches!(verdict, RestoreVerdict::Failed(_)));
    assert_eq!(calls(&world), ["verify"]);
    assert_eq!(live(&world), "old");
    assert!(detail(&verdict).contains("nothing was changed"));
}

#[test]
fn a_stack_that_cannot_be_stopped_is_started_again_on_its_data() {
    let world = harness("old");
    fail(&world, "stop");
    let verdict = run(&world);
    assert_eq!(calls(&world), ["verify", "stop", "start"]);
    assert_eq!(live(&world), "old");
    assert!(detail(&verdict).contains("started again on its previous data"));
}

#[test]
fn a_failed_safety_copy_starts_the_stack_again_with_the_volume_untouched() {
    let world = harness("old");
    fail(&world, "keep_copy");
    let verdict = run(&world);
    assert_eq!(calls(&world), ["verify", "stop", "keep_copy", "start"]);
    assert_eq!(live(&world), "old");
    assert!(detail(&verdict).contains("volume is untouched"));
}

#[test]
fn a_failed_unpack_puts_the_old_data_back_and_starts_the_stack() {
    let world = harness("old");
    fail(&world, "fill");
    let verdict = run(&world);
    assert!(matches!(verdict, RestoreVerdict::Failed(_)));
    assert_eq!(
        calls(&world),
        ["verify", "stop", "keep_copy", "fill", "put_back", "start"]
    );
    assert_eq!(live(&world), "old");
    assert!(detail(&verdict).contains("the old data was put back"));
}

#[test]
fn a_failed_unpack_whose_put_back_fails_names_the_safety_volume_and_leaves_the_stack_stopped() {
    let world = harness("old");
    fail(&world, "fill");
    fail(&world, "put_back");
    let verdict = run(&world);
    assert!(!calls(&world).contains(&"start".to_owned()));
    let text = detail(&verdict);
    assert!(text.contains("aegis-vault_data-pre-restore"), "{text}");
    assert!(text.contains("stopped"), "{text}");
}

#[test]
fn an_unhealthy_stack_is_rolled_back_to_the_old_data() {
    let world = harness("old");
    fail(&world, "wait_healthy");
    let verdict = run(&world);
    assert!(
        matches!(verdict, RestoreVerdict::RolledBack(_)),
        "{verdict:?}"
    );
    assert_eq!(
        calls(&world),
        [
            "verify",
            "stop",
            "keep_copy",
            "fill",
            "start",
            "wait_healthy",
            "stop",
            "put_back",
            "start"
        ]
    );
    assert_eq!(live(&world), "old");
}

#[test]
fn a_stack_that_does_not_start_on_the_archive_is_rolled_back_too() {
    let world = harness("old");
    world.0.lock().unwrap().failing.insert("start");
    let verdict = run(&world);
    assert!(calls(&world).contains(&"put_back".to_owned()));
    assert!(matches!(verdict, RestoreVerdict::Failed(_)));
    assert_eq!(live(&world), "old");
}

#[test]
fn a_failed_rollback_reports_where_the_old_data_is() {
    let world = harness("old");
    fail(&world, "wait_healthy");
    fail(&world, "put_back");
    let verdict = run(&world);
    assert!(matches!(verdict, RestoreVerdict::Failed(_)));
    assert!(detail(&verdict).contains("aegis-vault_data-pre-restore"));
    assert!(world.0.lock().unwrap().safety.is_some());
}

#[test]
fn a_stack_or_volume_that_is_not_declared_is_refused_before_docker_is_asked() {
    let world = harness("old");
    for (stack, volume) in [("plain", "data"), ("web", "data"), ("vault", "db")] {
        let refused = block_on(world.1.ticket(&target(stack, volume), patience()));
        assert_eq!(
            refused.unwrap_err(),
            RestoreError::Undeclared,
            "{stack}/{volume}"
        );
    }
    assert_eq!(calls(&world), Vec::<String>::new());
}

#[test]
fn a_safety_volume_left_by_an_earlier_restore_blocks_a_new_one() {
    let world = harness("old");
    world.0.lock().unwrap().safety = Some("precious".to_owned());
    let refused = block_on(world.1.ticket(&target("vault", "data"), patience()));
    assert_eq!(
        refused.unwrap_err(),
        RestoreError::SafetyKept("aegis-vault_data-pre-restore".to_owned())
    );
}

#[test]
fn the_listing_has_the_archives_of_the_volume_newest_first_and_says_whether_it_holds_data() {
    let world = harness("old");
    let listing = block_on(world.1.listing(&target("vault", "data"))).unwrap();
    let names: Vec<String> = listing.archives().iter().map(Archive::file_name).collect();
    assert_eq!(names, ["data-3000.tar.age", "data-1000.tar.age"]);
    assert_eq!(listing.content(), Content::Occupied);
    let empty = harness("");
    let listing = block_on(empty.1.listing(&target("vault", "data"))).unwrap();
    assert_eq!(listing.content(), Content::Empty);
}

#[test]
fn the_spool_file_sits_in_the_folder_of_the_stack_and_never_looks_like_an_archive() {
    let world = harness("old");
    let ticket = block_on(world.1.ticket(&target("vault", "data"), patience())).unwrap();
    assert_eq!(
        ticket.spool().as_str(),
        "/srv/backup/vault/.restore-5000.tar"
    );
    assert!(Archive::parse(".restore-5000.tar").is_none());
}

#[test]
fn only_an_archive_of_the_volume_can_be_read() {
    let world = harness("old");
    let this = target("vault", "data");
    let found = Archive::parse("data-3000.tar.age").unwrap();
    let file = block_on(world.1.archive_file(&this, &found)).unwrap();
    assert_eq!(file.as_str(), "/srv/backup/vault/data-3000.tar.age");
    let missing = Archive::parse("data-4000.tar.age").unwrap();
    let refused = block_on(world.1.archive_file(&this, &missing));
    assert_eq!(refused.unwrap_err(), RestoreError::NoArchive);
}
