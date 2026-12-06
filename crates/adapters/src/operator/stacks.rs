//! How the stacks an agent reported are listed.

use aegis_api::version_1::{BackupStatus, Punctuality, StackState, StackStatus, StatusReport};

use super::page::Page;

/// The word for the state of a stack.
pub(super) const fn word(state: StackState) -> &'static str {
    match state {
        StackState::Running => "running",
        StackState::Failed => "failed",
        StackState::Invalid => "invalid",
        StackState::Orphaned => "orphaned",
        StackState::Purged => "purged",
    }
}

/// Whether the state is a problem: a stack that failed or broke a rule. A stack that was removed
/// (orphaned, purged) is the expected outcome of removing it.
pub(super) const fn is_problem(state: StackState) -> bool {
    matches!(state, StackState::Failed | StackState::Invalid)
}

/// One stack of a report: its directory and state, then what the agent said about it.
pub(super) fn stack_lines(page: &mut Page, stack: &StackStatus) {
    let line = format!("  {}  {}", stack.directory(), word(stack.state()));
    page.flag(is_problem(stack.state()), line);
    page.indented("    ", stack.details());
    if let Some(backup) = stack.backup() {
        backup_lines(page, backup);
    }
}

/// The backups of a stack: when every volume was last backed up, as seconds since the Unix epoch
/// (`date -d @<seconds>` reads it), and why the last attempt failed. A failure or an overdue
/// backup is a finding.
fn backup_lines(page: &mut Page, backup: &BackupStatus) {
    let last = backup
        .last_success()
        .map_or_else(|| "never".to_owned(), |seconds| format!("{seconds} (unix)"));
    let overdue = backup.punctuality() == Punctuality::Overdue;
    let note = if overdue { ", overdue" } else { "" };
    let line = format!("    backup  last success {last}{note}");
    page.flag(overdue || backup.failure().is_some(), line);
    if let Some(reason) = backup.failure() {
        page.finding(format!("      backup failed: {reason}"));
    }
}

/// The stacks of a report, in the order the agent gave them.
pub(super) fn report_lines(page: &mut Page, report: &StatusReport) {
    for stack in report.stacks() {
        stack_lines(page, stack);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::page::Finding;

    fn stack(state: StackState) -> StackStatus {
        StackStatus::new("hosts/h/web", state, vec!["why".to_owned()])
    }

    fn finding_of(state: StackState) -> Finding {
        let mut page = Page::default();
        stack_lines(&mut page, &stack(state));
        page.finish().finding()
    }

    #[test]
    fn a_failed_or_invalid_stack_is_a_finding() {
        assert_eq!(finding_of(StackState::Failed), Finding::Found);
        assert_eq!(finding_of(StackState::Invalid), Finding::Found);
    }

    #[test]
    fn a_running_or_removed_stack_is_not_a_finding() {
        assert_eq!(finding_of(StackState::Running), Finding::Clean);
        assert_eq!(finding_of(StackState::Orphaned), Finding::Clean);
        assert_eq!(finding_of(StackState::Purged), Finding::Clean);
    }

    fn with_backup(backup: BackupStatus) -> StackStatus {
        StackStatus::new("hosts/h/web", StackState::Running, Vec::new()).with_backup(backup)
    }

    fn backup_page(backup: BackupStatus) -> crate::operator::page::Rendered {
        let mut page = Page::default();
        stack_lines(&mut page, &with_backup(backup));
        page.finish()
    }

    #[test]
    fn a_recent_backup_is_listed_and_is_not_a_finding() {
        let shown = backup_page(BackupStatus::new(Some(1700), None, Punctuality::OnTime));
        assert_eq!(
            shown.text(),
            "  hosts/h/web  running\n    backup  last success 1700 (unix)\n"
        );
        assert_eq!(shown.finding(), Finding::Clean);
    }

    #[test]
    fn an_overdue_backup_is_a_finding() {
        let shown = backup_page(BackupStatus::new(Some(1700), None, Punctuality::Overdue));
        assert!(shown.text().contains("last success 1700 (unix), overdue"));
        assert_eq!(shown.finding(), Finding::Found);
    }

    #[test]
    fn a_failed_backup_shows_its_reason_and_is_a_finding() {
        let failure = Some("pre-command: docker exited with 1".to_owned());
        let shown = backup_page(BackupStatus::new(None, failure, Punctuality::OnTime));
        assert!(shown.text().contains("last success never"));
        assert!(
            shown
                .text()
                .contains("backup failed: pre-command: docker exited with 1")
        );
        assert_eq!(shown.finding(), Finding::Found);
    }

    #[test]
    fn a_stack_is_listed_with_its_state_and_details() {
        let mut page = Page::default();
        stack_lines(&mut page, &stack(StackState::Orphaned));
        assert_eq!(page.finish().text(), "  hosts/h/web  orphaned\n    why\n");
    }
}
