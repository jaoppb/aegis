//! The drift and the recent events of `aegis status`.

use aegis_api::version_1::{ControllerStatus, DriftReason, Drifted, EventResult, EventStatus};

use super::page::Page;

/// The hosts and stacks that differ from the target, each a finding.
pub(super) fn drift(page: &mut Page, status: &ControllerStatus) {
    for drifted in status.drift() {
        page.finding(drift_line(drifted));
    }
}

fn drift_line(drifted: &Drifted) -> String {
    let reason = match drifted.reason() {
        DriftReason::Behind => "runs another commit than the target",
        DriftReason::NotRunning => "is not running the target",
    };
    let host = drifted.host();
    drifted.stack().map_or_else(
        || format!("drift {host}: {reason}"),
        |stack| format!("drift {stack} on {host}: {reason}"),
    )
}

/// The recent events, newest first within each host. They are information, never a finding.
pub(super) fn events(page: &mut Page, status: &ControllerStatus) {
    if status.events().is_empty() {
        return;
    }
    page.line("events");
    for event in status.events() {
        page.line(format!("  {}", event_line(event)));
    }
}

fn event_line(event: &EventStatus) -> String {
    let what = result_word(event.result());
    let subject = match (event.stack(), event.commit()) {
        (Some(stack), Some(commit)) => format!("{stack} {what} at {commit}"),
        _ => format!("no report: {what}"),
    };
    let took = event
        .took_ms()
        .map_or_else(String::new, |millis| format!(" in {millis}ms"));
    format!(
        "{} {subject}{took}, {}s ago",
        event.host(),
        event.seconds_ago()
    )
}

const fn result_word(result: EventResult) -> &'static str {
    match result {
        EventResult::Running => "running",
        EventResult::Failed => "failed",
        EventResult::Invalid => "invalid",
        EventResult::Orphaned => "orphaned",
        EventResult::Purged => "purged",
        EventResult::Unanswered => "unanswered",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::page::Finding;

    fn rendered(status: &ControllerStatus) -> (String, Finding) {
        let mut page = Page::default();
        drift(&mut page, status);
        events(&mut page, status);
        let done = page.finish();
        (done.text().to_owned(), done.finding())
    }

    #[test]
    fn a_drifted_stack_is_listed_and_is_a_finding() {
        let found = Drifted::new("box", DriftReason::NotRunning).of_stack("hosts/box/web");
        let status = ControllerStatus::new(None, Vec::new()).with_drift(vec![found]);
        let (text, finding) = rendered(&status);
        assert!(text.contains("drift hosts/box/web on box: is not running the target"));
        assert_eq!(finding, Finding::Found);
    }

    #[test]
    fn events_are_listed_and_are_never_a_finding() {
        let stack = EventStatus::new("box", EventResult::Failed, 12)
            .of_stack("abc1234", "hosts/box/web")
            .lasting(Some(1500));
        let silent = EventStatus::new("box", EventResult::Unanswered, 70);
        let status = ControllerStatus::new(None, Vec::new()).with_events(vec![stack, silent]);
        let (text, finding) = rendered(&status);
        assert!(text.contains("  box hosts/box/web failed at abc1234 in 1500ms, 12s ago"));
        assert!(text.contains("  box no report: unanswered, 70s ago"));
        assert_eq!(finding, Finding::Clean);
    }

    #[test]
    fn a_status_without_drift_or_events_adds_nothing() {
        let (text, finding) = rendered(&ControllerStatus::new(None, Vec::new()));
        assert_eq!((text.trim(), finding), ("", Finding::Clean));
    }
}
