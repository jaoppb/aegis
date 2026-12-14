//! Maps a reconcile [`Report`] onto the `/v1` wire types.

use aegis_api::version_1::{self as wire, StackState, StackStatus, StatusReport};
use aegis_application::StackBackups;
use aegis_domain::{
    BackupStatus, Deployment, Punctuality, Rejection, RepoPath, Report, StackReport,
};

pub(super) fn status_report(report: &Report) -> StatusReport {
    let origin = report.origin();
    let stacks = report.stacks().iter().map(stack_status).collect();
    StatusReport::new(origin.host().as_str(), origin.commit().as_str(), stacks)
}

/// `report` with the standing of the backups of each stack that declares them.
pub(super) fn with_backups(report: &StatusReport, backups: &StackBackups) -> StatusReport {
    let stacks = report
        .stacks()
        .iter()
        .map(|stack| annotated(stack, backups));
    let annotated = StatusReport::new(report.host(), report.commit(), stacks.collect());
    report
        .took_ms()
        .map_or_else(|| annotated.clone(), |took| annotated.clone().lasting(took))
}

fn annotated(stack: &StackStatus, backups: &StackBackups) -> StackStatus {
    let directory = RepoPath::new(stack.directory()).ok();
    let standing = directory.and_then(|each| backups.for_directory(&each));
    standing.map_or_else(
        || stack.clone(),
        |status| stack.clone().with_backup(backup_status(status)),
    )
}

fn backup_status(status: &BackupStatus) -> wire::BackupStatus {
    let failure = status.failure().map(|detail| detail.as_str().to_owned());
    let punctuality = match status.punctuality() {
        Punctuality::OnTime => wire::Punctuality::OnTime,
        Punctuality::Overdue => wire::Punctuality::Overdue,
    };
    let last = status.last_success().map(aegis_domain::Moment::seconds);
    wire::BackupStatus::new(last, failure, punctuality)
}

fn stack_status(report: &StackReport) -> StackStatus {
    let directory = report.directory().as_str();
    match report.deployment() {
        Deployment::Running => StackStatus::new(directory, StackState::Running, Vec::new()),
        Deployment::Failed(detail) => StackStatus::new(
            directory,
            StackState::Failed,
            vec![detail.as_str().to_owned()],
        ),
        Deployment::Orphaned(remains) => {
            let kept = remains.iter().map(|each| each.as_str().to_owned());
            StackStatus::new(directory, StackState::Orphaned, kept.collect())
        }
        Deployment::Purged => {
            let note = "purged, safe to delete dir".to_owned();
            StackStatus::new(directory, StackState::Purged, vec![note])
        }
        Deployment::Invalid(violations) => {
            let details = violations.iter().map(ToString::to_string).collect();
            StackStatus::new(directory, StackState::Invalid, details)
        }
    }
}

/// A stack the loader or the validation rules rejected, as every agent will report it.
pub(super) fn rejection_status(rejection: &Rejection) -> StackStatus {
    let details = rejection.violations().iter().map(ToString::to_string);
    let directory = rejection.directory().as_str();
    StackStatus::new(directory, StackState::Invalid, details.collect())
}

#[cfg(test)]
mod tests {
    use aegis_application::StackBackup;
    use aegis_domain::{
        Archive, Archives, BackupPolicy, Detail, HostPath, Interval, Keep, Moment, Recipient,
        Recipients, Remains, Schedule, Snapshot, VolumeName, VolumeNames,
    };

    use super::*;

    fn backups_of(directory: &str) -> StackBackups {
        let schedule = Schedule::new(Interval::parse("1h").unwrap(), Keep::new(1).unwrap());
        let keys = Recipients::new(vec![Recipient::new("age1abc").unwrap()]);
        let data = VolumeName::new("data").unwrap();
        let policy = BackupPolicy::new(HostPath::new("/srv/b").unwrap(), schedule, keys)
            .backing_up(VolumeNames::new(vec![data.clone()]));
        let made = Archive::new(data, Moment::from_seconds(5000));
        let snapshot = Snapshot::new(Archives::new(vec![made]), Moment::from_seconds(5100));
        let standing = policy.standing(&snapshot, Some(Detail::new("disk full")));
        let directory = RepoPath::new(directory).unwrap();
        StackBackups::new(vec![StackBackup::new(directory, standing)])
    }

    #[test]
    fn a_stack_that_backs_up_carries_its_standing_and_the_others_do_not() {
        let plain = StackStatus::new("hosts/h/plain", StackState::Running, Vec::new());
        let vault = StackStatus::new("hosts/h/vault", StackState::Running, Vec::new());
        let report = StatusReport::new("h", "abc1234", vec![plain, vault]);
        let backups = backups_of("hosts/h/vault");
        let shown = with_backups(&report, &backups);
        assert!(shown.stacks()[0].backup().is_none());
        let backup = shown.stacks()[1].backup().unwrap();
        assert_eq!(backup.last_success(), Some(5000));
        assert_eq!(backup.failure(), Some("disk full"));
        assert_eq!(backup.punctuality(), wire::Punctuality::OnTime);
    }

    #[test]
    fn an_orphaned_stack_lists_what_was_kept() {
        let kept = Remains::new(vec![Detail::new("volume aegis-old_data")]);
        let status = stack_status(&StackReport::new(
            aegis_domain::RepoPath::new("hosts/h/old").unwrap(),
            Deployment::Orphaned(kept),
        ));
        assert_eq!(status.state(), StackState::Orphaned);
        assert_eq!(status.details(), ["volume aegis-old_data"]);
    }

    #[test]
    fn a_purged_stack_says_its_directory_can_be_deleted() {
        let status = stack_status(&StackReport::new(
            aegis_domain::RepoPath::new("hosts/h/old").unwrap(),
            Deployment::Purged,
        ));
        assert_eq!(status.state(), StackState::Purged);
        assert_eq!(status.details(), ["purged, safe to delete dir"]);
    }
}
