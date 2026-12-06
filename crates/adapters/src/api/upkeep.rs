//! What the agent does between reconciles to keep its stacks' volumes backed up: the duty, what it
//! remembers of the last round, and the report it pushes when the standing of a backup changes.

use aegis_api::version_1::StatusReport;
use aegis_application::{Duty, Failures, Round, StackBackups};
use tokio::sync::Mutex;

use super::wire::with_backups;
use crate::{DockerBackup, FsVault, SystemCalendar};

/// The backups the agent makes: Docker copies the volumes, the filesystem keeps the archives.
pub(super) type Tending = Duty<DockerBackup, FsVault, SystemCalendar>;

/// What the last round found and the last report of a reconcile.
#[derive(Default)]
struct Memory {
    failures: Failures,
    backups: StackBackups,
    report: Option<StatusReport>,
}

/// The backup duty and what the agent remembers for it.
pub(super) struct Upkeep {
    duty: Tending,
    memory: Mutex<Memory>,
}

impl Upkeep {
    pub(super) fn new(duty: Tending) -> Self {
        Self {
            duty,
            memory: Mutex::new(Memory::default()),
        }
    }

    /// Remember the `report` of a reconcile and give it back with the standing of the backups.
    pub(super) async fn annotate(&self, report: StatusReport) -> StatusReport {
        let mut memory = self.memory.lock().await;
        let annotated = with_backups(&report, &memory.backups);
        memory.report = Some(report);
        annotated
    }

    /// One round of the duty. The report to push, when the standing of a backup changed since the
    /// round before and a reconcile has reported.
    pub(super) async fn tend(&self) -> Option<StatusReport> {
        let failures = self.memory.lock().await.failures.clone();
        let round = self.duty.tend(&failures).await;
        self.remember(round).await
    }

    async fn remember(&self, round: Round) -> Option<StatusReport> {
        let mut memory = self.memory.lock().await;
        let changed = memory.backups != *round.backups();
        memory.failures = round.failures().clone();
        memory.backups = round.backups().clone();
        let shown = memory.report.as_ref().filter(|_| changed);
        let pushed = shown.map(|report| with_backups(report, &memory.backups));
        drop(memory);
        pushed
    }
}

#[cfg(test)]
mod tests {
    use aegis_api::version_1::{StackState, StackStatus};
    use aegis_application::{Backups, Repository};
    use aegis_domain::{HostName, HostPath};

    use super::*;
    use crate::{FsRepo, HostValues, SerdeStackParser, SopsCheck};

    const COMPOSE: &str = "services:\n  app:\n    image: busybox:1\n    volumes:\n      - data:/data\nvolumes:\n  data: {}\n";

    /// A checkout with one stack that backs `data` up with a Docker that is not there.
    async fn upkeep(name: &str) -> Upkeep {
        let root = std::env::temp_dir().join(format!("aegis-upkeep-{}-{name}", std::process::id()));
        tokio::fs::remove_dir_all(&root).await.ok();
        let stack = root.join("checkout/hosts/box/vault");
        tokio::fs::create_dir_all(&stack).await.unwrap();
        let compose = stack.join("compose.yaml");
        tokio::fs::write(compose, COMPOSE).await.unwrap();
        let policy = format!(
            "[backup]\nvolumes = [\"data\"]\n[backup.archive]\ndestination = \"{}\"\nrecipients = [\"age1abc\"]\n[backup.schedule]\nevery = \"1h\"\nkeep = 2\n",
            root.join("backups").display()
        );
        tokio::fs::write(stack.join("aegis.toml"), policy)
            .await
            .unwrap();
        let repository = Repository::new(
            FsRepo::new(root.join("checkout")),
            SerdeStackParser::new(HostValues::none()),
            SopsCheck,
        );
        let docker = DockerBackup::with_program("/nonexistent/aegis-docker").with_image("img");
        let backups = Backups::new(docker, FsVault, SystemCalendar);
        let checkout = HostPath::new(root.join("checkout").display().to_string()).unwrap();
        let duty = Duty::new(HostName::new("box").unwrap(), backups, repository);
        Upkeep::new(duty.keeping_out_of(checkout))
    }

    fn reported() -> StatusReport {
        let stack = StackStatus::new("hosts/box/vault", StackState::Running, Vec::new());
        StatusReport::new("box", "abc1234", vec![stack])
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    async fn pushes_the_failure() {
        let kept = upkeep("pushed").await;
        assert!(
            kept.annotate(reported()).await.stacks()[0]
                .backup()
                .is_none()
        );
        let pushed = kept.tend().await.unwrap();
        let backup = pushed.stacks()[0].backup().unwrap();
        assert!(backup.failure().is_some());
        assert_eq!(backup.last_success(), None);
    }

    async fn carries_the_last_round() {
        let kept = upkeep("carried").await;
        assert!(kept.tend().await.is_none());
        let shown = kept.annotate(reported()).await;
        assert!(shown.stacks()[0].backup().unwrap().failure().is_some());
    }

    async fn stays_quiet() {
        let kept = upkeep("quiet").await;
        kept.annotate(reported()).await;
        assert!(kept.tend().await.is_some());
        assert!(kept.tend().await.is_none());
    }

    #[test]
    fn a_failed_backup_reaches_the_report_pushed_after_the_round() {
        runtime().block_on(pushes_the_failure());
    }

    #[test]
    fn a_later_reconcile_report_carries_the_standing_of_the_last_round() {
        runtime().block_on(carries_the_last_round());
    }

    #[test]
    fn nothing_is_pushed_when_the_standing_did_not_change() {
        runtime().block_on(stays_quiet());
    }
}
