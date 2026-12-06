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
