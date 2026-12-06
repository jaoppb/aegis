//! Scheduled backups of a stack's named volumes: the `[backup]` policy of an `aegis.toml`, the
//! archives it leaves behind and the standing of a stack's backups.

use std::cmp::Reverse;
use std::fmt;
use std::time::Duration;

use crate::deployment::Detail;
use crate::value::{HostPath, ServiceName, ValueError, VolumeName, collection, string_newtype};

/// The end of the name of a finished archive.
const ARCHIVE_SUFFIX: &str = ".tar.age";

/// The end of the name of an archive that is still being written.
const PARTIAL_SUFFIX: &str = ".partial";

/// A backup is overdue when the newest archive is older than this many intervals.
const OVERDUE_INTERVALS: u32 = 2;

/// The shortest interval between two backups of a stack.
const SHORTEST_INTERVAL: Duration = Duration::from_mins(1);

fn validate_recipient(value: &str) -> Result<(), ValueError> {
    if !value.starts_with("age1") {
        return Err(ValueError::BadPrefix);
    }
    let bad = value
        .chars()
        .find(|candidate| !candidate.is_ascii_lowercase() && !candidate.is_ascii_digit());
    bad.map_or(Ok(()), |found| Err(ValueError::ForbiddenChar(found)))
}

fn validate_word(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    let bad = value.chars().find(|candidate| *candidate == '\0');
    bad.map_or(Ok(()), |found| Err(ValueError::ForbiddenChar(found)))
}

string_newtype!(
    /// A public `age1...` key a backup is encrypted to. Only public keys are ever declared.
    Recipient,
    validate_recipient
);
string_newtype!(
    /// One word of the command a backup runs in a service.
    ArgWord,
    validate_word
);

collection!(
    /// The keys a backup is encrypted to.
    Recipients,
    Recipient
);
collection!(
    /// The words of a command, in order.
    Argv,
    ArgWord
);
collection!(
    /// Named volumes, by their name in the compose file.
    VolumeNames,
    VolumeName
);

/// A point in time, in whole seconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(u64);

impl Moment {
    /// The moment `seconds` after the Unix epoch.
    #[must_use]
    pub const fn from_seconds(seconds: u64) -> Self {
        Self(seconds)
    }

    /// Seconds since the Unix epoch.
    #[must_use]
    pub const fn seconds(self) -> u64 {
        self.0
    }

    /// How long after `earlier` this moment is; zero when `earlier` is not earlier.
    #[must_use]
    pub const fn since(self, earlier: Self) -> Duration {
        Duration::from_secs(self.0.saturating_sub(earlier.0))
    }
}

impl fmt::Display for Moment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// How long to wait between two backups, at least a minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval(Duration);

impl Interval {
    /// An interval of `length`.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::BadInterval`] when `length` is under a minute.
    pub fn new(length: Duration) -> Result<Self, ValueError> {
        (length >= SHORTEST_INTERVAL)
            .then_some(Self(length))
            .ok_or(ValueError::BadInterval)
    }

    /// The interval written as a count and a unit, such as `30m`, `24h` or `7d`.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::BadInterval`] for anything else, or an interval under a minute.
    pub fn parse(text: &str) -> Result<Self, ValueError> {
        let split = text.len().saturating_sub(1);
        let (digits, unit) = text
            .split_at_checked(split)
            .ok_or(ValueError::BadInterval)?;
        let seconds = match unit {
            "s" => 1,
            "m" => 60,
            "h" => 3600,
            "d" => 86_400,
            _ => return Err(ValueError::BadInterval),
        };
        let count: u64 = digits.parse().map_err(|_| ValueError::BadInterval)?;
        let total = count.checked_mul(seconds).ok_or(ValueError::BadInterval)?;
        Self::new(Duration::from_secs(total))
    }

    /// The length of the interval.
    #[must_use]
    pub const fn length(self) -> Duration {
        self.0
    }

    const fn overdue_after(self) -> Duration {
        self.0.saturating_mul(OVERDUE_INTERVALS)
    }
}

/// How many archives of a volume are kept, at least one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keep(usize);

impl Keep {
    /// Keep `count` archives of each volume.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::ZeroKeep`] when `count` is zero.
    pub fn new(count: usize) -> Result<Self, ValueError> {
        (count > 0)
            .then_some(Self(count))
            .ok_or(ValueError::ZeroKeep)
    }

    /// The number of archives kept.
    #[must_use]
    pub const fn count(self) -> usize {
        self.0
    }
}

/// How often a backup is taken and how many are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    every: Interval,
    keep: Keep,
}

impl Schedule {
    /// A backup `every` interval, keeping `keep` archives of each volume.
    #[must_use]
    pub const fn new(every: Interval, keep: Keep) -> Self {
        Self { every, keep }
    }

    /// The time between two backups.
    #[must_use]
    pub const fn every(self) -> Interval {
        self.every
    }

    /// The archives kept of each volume.
    #[must_use]
    pub const fn keep(self) -> Keep {
        self.keep
    }
}

/// A command a backup runs in a running service before it copies, such as `sqlite3 ... .backup`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreCommand {
    service: ServiceName,
    argv: Argv,
}

impl PreCommand {
    /// Run `argv` in `service`.
    #[must_use]
    pub const fn new(service: ServiceName, argv: Argv) -> Self {
        Self { service, argv }
    }

    /// The service the command runs in.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// The command and its arguments.
    #[must_use]
    pub const fn argv(&self) -> &Argv {
        &self.argv
    }
}

/// Whether the stack's services stop while a volume is copied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Stopping {
    /// The services keep running: the copy is crash-consistent, or the pre-command made it safe.
    #[default]
    Never,
    /// The services are stopped for the copy and started again afterwards.
    Briefly,
}

/// What makes the copy of a volume consistent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Consistency {
    stopping: Stopping,
    pre: Option<PreCommand>,
}

impl Consistency {
    /// The same consistency with `stopping`.
    #[must_use]
    pub fn stopping(self, stopping: Stopping) -> Self {
        Self { stopping, ..self }
    }

    /// The same consistency that runs `pre` before the copy.
    #[must_use]
    pub fn running(self, pre: PreCommand) -> Self {
        Self {
            pre: Some(pre),
            ..self
        }
    }

    /// Whether the services stop for the copy.
    #[must_use]
    pub const fn stops(&self) -> Stopping {
        self.stopping
    }

    /// The command that runs before the copy, when there is one.
    #[must_use]
    pub const fn pre_command(&self) -> Option<&PreCommand> {
        self.pre.as_ref()
    }
}

/// What a stack backs up and how the copy is made consistent.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sources {
    volumes: VolumeNames,
    consistency: Consistency,
}

/// The `[backup]` table of an `aegis.toml`: scheduled, encrypted copies of named volumes into a
/// directory of the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupPolicy {
    destination: HostPath,
    schedule: Schedule,
    recipients: Recipients,
    sources: Sources,
}

impl BackupPolicy {
    /// A backup into `destination` on `schedule`, encrypted to `recipients`, of no volume yet.
    #[must_use]
    pub fn new(destination: HostPath, schedule: Schedule, recipients: Recipients) -> Self {
        let sources = Sources {
            volumes: VolumeNames::default(),
            consistency: Consistency::default(),
        };
        Self {
            destination,
            schedule,
            recipients,
            sources,
        }
    }

    /// The same policy that backs up `volumes`.
    #[must_use]
    pub fn backing_up(self, volumes: VolumeNames) -> Self {
        let sources = Sources {
            volumes,
            ..self.sources
        };
        Self { sources, ..self }
    }

    /// The same policy with `consistency`.
    #[must_use]
    pub fn with_consistency(self, consistency: Consistency) -> Self {
        let sources = Sources {
            consistency,
            ..self.sources
        };
        Self { sources, ..self }
    }

    /// The directory of the host the archives go to, below which each stack has its own.
    #[must_use]
    pub const fn destination(&self) -> &HostPath {
        &self.destination
    }

    /// How often a backup is taken and how many are kept.
    #[must_use]
    pub const fn schedule(&self) -> Schedule {
        self.schedule
    }

    /// The keys the archives are encrypted to.
    #[must_use]
    pub const fn recipients(&self) -> &Recipients {
        &self.recipients
    }

    /// The volumes that are backed up.
    #[must_use]
    pub const fn volumes(&self) -> &VolumeNames {
        &self.sources.volumes
    }

    /// What makes the copy consistent.
    #[must_use]
    pub const fn consistency(&self) -> &Consistency {
        &self.sources.consistency
    }

    /// Whether a volume has no archive yet or its newest one is as old as the interval.
    #[must_use]
    pub fn is_due(&self, snapshot: &Snapshot) -> bool {
        let every = self.schedule.every.length();
        self.volumes()
            .iter()
            .any(|volume| snapshot.age_of(volume).is_none_or(|age| age >= every))
    }

    fn punctuality(&self, snapshot: &Snapshot) -> Punctuality {
        let limit = self.schedule.every.overdue_after();
        let late = |volume: &VolumeName| snapshot.age_of(volume).is_some_and(|age| age > limit);
        let overdue = self.volumes().iter().find(|volume| late(volume));
        overdue.map_or(Punctuality::OnTime, |_| Punctuality::Overdue)
    }

    /// How the backups stand: the oldest newest archive of the volumes, the last failure, and
    /// whether any volume's newest archive is older than two intervals.
    #[must_use]
    pub fn standing(&self, snapshot: &Snapshot, failure: Option<Detail>) -> BackupStatus {
        BackupStatus {
            last_success: snapshot.oldest_newest(self.volumes()),
            failure,
            punctuality: self.punctuality(snapshot),
        }
    }
}

/// A finished archive: a volume as it was at a moment, written to `<volume>-<seconds>.tar.age`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archive {
    volume: VolumeName,
    taken: Moment,
}

impl Archive {
    /// The archive of `volume` taken at `taken`.
    #[must_use]
    pub const fn new(volume: VolumeName, taken: Moment) -> Self {
        Self { volume, taken }
    }

    /// The archive a file name stands for; `None` for any other name.
    #[must_use]
    pub fn parse(file: &str) -> Option<Self> {
        let stem = file.strip_suffix(ARCHIVE_SUFFIX)?;
        let (volume, seconds) = stem.rsplit_once('-')?;
        let taken = Moment::from_seconds(seconds.parse().ok()?);
        Some(Self::new(VolumeName::new(volume).ok()?, taken))
    }

    /// Whether `file` is the name of an archive that was never finished.
    #[must_use]
    pub fn is_partial(file: &str) -> bool {
        file.ends_with(PARTIAL_SUFFIX)
    }

    /// The volume.
    #[must_use]
    pub const fn volume(&self) -> &VolumeName {
        &self.volume
    }

    /// When it was taken.
    #[must_use]
    pub const fn taken(&self) -> Moment {
        self.taken
    }

    /// The name of the finished file.
    #[must_use]
    pub fn file_name(&self) -> String {
        format!("{}-{}{ARCHIVE_SUFFIX}", self.volume, self.taken)
    }

    /// The name the file has while it is written.
    #[must_use]
    pub fn partial_name(&self) -> String {
        format!("{}{PARTIAL_SUFFIX}", self.file_name())
    }
}

collection!(
    /// The archives found in a stack's backup directory.
    Archives,
    Archive
);

impl Archives {
    fn newest(&self, volume: &VolumeName) -> Option<&Archive> {
        let own = self.iter().filter(|archive| archive.volume == *volume);
        own.max_by_key(|archive| archive.taken)
    }

    /// The archives of `volume` beyond the `keep` newest, which retention deletes.
    #[must_use]
    pub fn surplus(&self, volume: &VolumeName, keep: Keep) -> Self {
        let mut own: Vec<&Archive> = self.iter().filter(|each| each.volume == *volume).collect();
        own.sort_by_key(|archive| Reverse(archive.taken));
        own.into_iter().skip(keep.count()).cloned().collect()
    }
}

/// The archives found at a moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    archives: Archives,
    now: Moment,
}

impl Snapshot {
    /// What `archives` held at `now`.
    #[must_use]
    pub const fn new(archives: Archives, now: Moment) -> Self {
        Self { archives, now }
    }

    /// The archives.
    #[must_use]
    pub const fn archives(&self) -> &Archives {
        &self.archives
    }

    /// The moment of the snapshot.
    #[must_use]
    pub const fn now(&self) -> Moment {
        self.now
    }

    fn age_of(&self, volume: &VolumeName) -> Option<Duration> {
        let newest = self.archives.newest(volume)?;
        Some(self.now.since(newest.taken))
    }

    fn oldest_newest(&self, volumes: &VolumeNames) -> Option<Moment> {
        let newest = volumes
            .iter()
            .map(|volume| self.archives.newest(volume).map(Archive::taken));
        newest.collect::<Option<Vec<Moment>>>()?.into_iter().min()
    }
}

/// Whether the backups of a stack are as recent as they should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Punctuality {
    /// Every volume with an archive has a recent one.
    OnTime,
    /// A volume's newest archive is older than two intervals.
    Overdue,
}

/// What a host says about the backups of one stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupStatus {
    last_success: Option<Moment>,
    failure: Option<Detail>,
    punctuality: Punctuality,
}

impl BackupStatus {
    /// When every volume was last backed up, when it has been. It is the oldest of the newest
    /// archives, so one neglected volume shows.
    #[must_use]
    pub const fn last_success(&self) -> Option<Moment> {
        self.last_success
    }

    /// Why the last attempt failed, when it did. It never holds the contents of a volume.
    #[must_use]
    pub const fn failure(&self) -> Option<&Detail> {
        self.failure.as_ref()
    }

    /// Whether the backups are overdue.
    #[must_use]
    pub const fn punctuality(&self) -> Punctuality {
        self.punctuality
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(name: &str) -> VolumeName {
        VolumeName::new(name).unwrap()
    }

    fn policy(volumes: &[&str]) -> BackupPolicy {
        let schedule = Schedule::new(Interval::parse("1h").unwrap(), Keep::new(2).unwrap());
        let recipients = Recipients::new(vec![Recipient::new("age1abc").unwrap()]);
        let names = volumes.iter().map(|name| volume(name)).collect();
        BackupPolicy::new(HostPath::new("/srv/backup").unwrap(), schedule, recipients)
            .backing_up(names)
    }

    fn snapshot(files: &[&str], now: u64) -> Snapshot {
        let archives = files
            .iter()
            .filter_map(|file| Archive::parse(file))
            .collect();
        Snapshot::new(archives, Moment::from_seconds(now))
    }

    #[test]
    fn an_interval_is_a_count_and_a_unit_of_at_least_a_minute() {
        assert_eq!(
            Interval::parse("90s").unwrap().length(),
            Duration::from_secs(90)
        );
        assert_eq!(
            Interval::parse("24h").unwrap().length(),
            Duration::from_hours(24)
        );
        assert_eq!(
            Interval::parse("7d").unwrap().length(),
            Duration::from_hours(168)
        );
        let bad = ["", "h", "10", "1x", "-1h", "30s", "0m", "1 h"];
        let refused = |text: &&str| Interval::parse(text) == Err(ValueError::BadInterval);
        assert!(bad.iter().all(refused));
    }

    #[test]
    fn at_least_one_archive_is_kept() {
        assert_eq!(Keep::new(0), Err(ValueError::ZeroKeep));
        assert_eq!(Keep::new(3).unwrap().count(), 3);
    }

    #[test]
    fn a_recipient_is_a_public_age_key() {
        assert!(Recipient::new("age1qqqq0z9").is_ok());
        assert_eq!(
            Recipient::new("AGE-SECRET-KEY-1"),
            Err(ValueError::BadPrefix)
        );
        assert_eq!(
            Recipient::new("age1Abc"),
            Err(ValueError::ForbiddenChar('A'))
        );
    }

    #[test]
    fn an_archive_name_round_trips_and_other_names_are_not_archives() {
        let archive = Archive::new(volume("vault-data"), Moment::from_seconds(1700));
        assert_eq!(archive.file_name(), "vault-data-1700.tar.age");
        assert_eq!(Archive::parse(&archive.file_name()), Some(archive.clone()));
        assert_eq!(archive.partial_name(), "vault-data-1700.tar.age.partial");
        assert_eq!(Archive::parse("notes.txt"), None);
        assert_eq!(Archive::parse("data-x.tar.age"), None);
        assert!(Archive::is_partial("data-1.tar.age.partial"));
    }

    #[test]
    fn a_volume_without_an_archive_is_due() {
        let policy = policy(&["data"]);
        assert!(policy.is_due(&snapshot(&[], 5000)));
    }

    #[test]
    fn a_volume_is_due_once_its_newest_archive_is_as_old_as_the_interval() {
        let policy = policy(&["data"]);
        assert!(!policy.is_due(&snapshot(&["data-1000.tar.age"], 4599)));
        assert!(policy.is_due(&snapshot(&["data-1000.tar.age"], 4600)));
    }

    #[test]
    fn a_stack_is_due_when_any_one_of_its_volumes_is() {
        let policy = policy(&["data", "db"]);
        let files = ["data-4000.tar.age", "db-100.tar.age"];
        assert!(policy.is_due(&snapshot(&files, 4100)));
    }

    #[test]
    fn retention_keeps_the_newest_archives_of_each_volume_apart() {
        let files = [
            "data-100.tar.age",
            "data-300.tar.age",
            "data-200.tar.age",
            "db-50.tar.age",
        ];
        let found = snapshot(&files, 400);
        let surplus = found
            .archives()
            .surplus(&volume("data"), Keep::new(2).unwrap());
        let names: Vec<String> = surplus.iter().map(Archive::file_name).collect();
        assert_eq!(names, ["data-100.tar.age"]);
        let none = found
            .archives()
            .surplus(&volume("db"), Keep::new(2).unwrap());
        assert!(none.is_empty());
    }

    #[test]
    fn the_standing_is_overdue_past_two_intervals_and_on_time_before() {
        let policy = policy(&["data"]);
        let on_time = policy.standing(&snapshot(&["data-1000.tar.age"], 8200), None);
        assert_eq!(on_time.punctuality(), Punctuality::OnTime);
        let late = policy.standing(&snapshot(&["data-1000.tar.age"], 8201), None);
        assert_eq!(late.punctuality(), Punctuality::Overdue);
        assert_eq!(late.last_success(), Some(Moment::from_seconds(1000)));
    }

    #[test]
    fn the_last_success_is_the_oldest_newest_archive_and_missing_when_a_volume_has_none() {
        let policy = policy(&["data", "db"]);
        let both = ["data-900.tar.age", "db-500.tar.age", "db-100.tar.age"];
        let found = policy.standing(&snapshot(&both, 1000), None);
        assert_eq!(found.last_success(), Some(Moment::from_seconds(500)));
        let missing = policy.standing(&snapshot(&["data-900.tar.age"], 1000), None);
        assert_eq!(missing.last_success(), None);
    }

    #[test]
    fn a_failure_is_carried_into_the_standing() {
        let policy = policy(&["data"]);
        let failure = Some(Detail::new("no space left"));
        let standing = policy.standing(&snapshot(&[], 10), failure);
        assert_eq!(
            standing.failure().map(Detail::as_str),
            Some("no space left")
        );
    }
}
