//! The drift and the recent events of `aegis status`.

use aegis_api::version_1::{
    ApprovalKind, ControllerStatus, DriftReason, Drifted, EventResult, EventStatus,
    PendingApproval, ServiceDrift, ServiceDriftKind,
};

use super::page::Page;

/// The hosts and stacks that differ from the target, each a finding.
pub(super) fn drift(page: &mut Page, status: &ControllerStatus) {
    for drifted in status.drift() {
        page.finding(drift_line(drifted));
    }
}

fn drift_line(drifted: &Drifted) -> String {
    match drifted.reason() {
        DriftReason::TagsNotAllowed => tag_line(drifted, "a tag is outside AEGIS_ENROLL_TAGS"),
        DriftReason::TagsNotApplied => tag_line(
            drifted,
            "tailscale did not apply the tags, retried every poll",
        ),
        _ => stack_line(drifted),
    }
}

/// A node whose device has other tags than git, and why they stay so.
fn tag_line(drifted: &Drifted, why: &str) -> String {
    let node = drifted.node().unwrap_or_default();
    let stack = drifted.stack().unwrap_or_default();
    let (actual, declared) = (drifted.actual().join(" "), drifted.declared().join(" "));
    let host = drifted.host();
    format!("drift {node} ({stack} on {host}): carries {actual}, git says {declared}: {why}")
}

fn stack_line(drifted: &Drifted) -> String {
    let reason = match drifted.reason() {
        DriftReason::Behind => "runs another commit than the target".to_owned(),
        DriftReason::NotRunning => "is not running the target".to_owned(),
        DriftReason::Diverged => diverged(drifted.services()),
        DriftReason::TagsNotAllowed | DriftReason::TagsNotApplied => String::new(),
    };
    let host = drifted.host();
    drifted.stack().map_or_else(
        || format!("drift {host}: {reason}"),
        |stack| format!("drift {stack} on {host}: {reason}"),
    )
}

/// What the agent's probe found: each service and how it differs.
fn diverged(services: &[ServiceDrift]) -> String {
    let each = services.iter().map(|drift| {
        let how = match drift.kind() {
            ServiceDriftKind::Missing => "is missing",
            ServiceDriftKind::Stopped => "is stopped",
            ServiceDriftKind::Extra => "is not declared",
            ServiceDriftKind::Changed => "was changed outside Aegis",
        };
        format!("service {} {how}", drift.service())
    });
    let listed: Vec<String> = each.collect();
    format!("differs from the target: {}", listed.join(", "))
}

/// The nodes that advertise something the tailnet has not approved, each a finding, and why the
/// approvals could not be read, which is information.
pub(super) fn approvals(page: &mut Page, status: &ControllerStatus) {
    for pending in status.pending_approvals() {
        page.finding(approval_line(pending));
    }
    if let Some(reason) = status.approvals_unread() {
        page.line(format!("approvals unknown: {reason}"));
    }
}

fn approval_line(pending: &PendingApproval) -> String {
    let what = match pending.kind() {
        ApprovalKind::Routes => "subnet routes",
        ApprovalKind::ExitNode => "the exit node",
    };
    let (node, stack, host) = (pending.node(), pending.stack(), pending.host());
    format!("approval {node} ({stack} on {host}): {what} wait for the tailnet to approve them")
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
        approvals(&mut page, status);
        events(&mut page, status);
        let done = page.finish();
        (done.text().to_owned(), done.finding())
    }

    #[test]
    fn a_stack_whose_services_were_changed_outside_aegis_names_them() {
        let services = vec![
            ServiceDrift::new("db", ServiceDriftKind::Stopped),
            ServiceDrift::new("cache", ServiceDriftKind::Missing),
        ];
        let found = Drifted::new("box", DriftReason::Diverged)
            .of_stack("hosts/box/web")
            .with_services(services);
        let status = ControllerStatus::new(None, Vec::new()).with_drift(vec![found]);
        let (text, finding) = rendered(&status);
        assert!(text.contains(
            "drift hosts/box/web on box: differs from the target: service db is stopped, service cache is missing"
        ));
        assert_eq!(finding, Finding::Found);
    }

    #[test]
    fn a_drifted_stack_is_listed_and_is_a_finding() {
        let found = Drifted::new("box", DriftReason::NotRunning).of_stack("hosts/box/web");
        let status = ControllerStatus::new(None, Vec::new()).with_drift(vec![found]);
        let (text, finding) = rendered(&status);
        assert!(text.contains("drift hosts/box/web on box: is not running the target"));
        assert_eq!(finding, Finding::Found);
    }

    fn drifted(reason: DriftReason) -> Drifted {
        Drifted::new("jao-server", reason)
            .of_stack("hosts/jao-server/vaultwarden")
            .of_node("vaultwarden")
            .with_tags(
                vec!["tag:web".to_owned(), "tag:vaultwarden".to_owned()],
                vec!["tag:web".to_owned()],
            )
    }

    #[test]
    fn a_node_with_other_tags_is_listed_with_both_lists_and_why() {
        let status = ControllerStatus::new(None, Vec::new()).with_drift(vec![
            drifted(DriftReason::TagsNotAllowed),
            drifted(DriftReason::TagsNotApplied),
        ]);
        let (text, finding) = rendered(&status);
        let line = "drift vaultwarden (hosts/jao-server/vaultwarden on jao-server): \
                    carries tag:web, git says tag:web tag:vaultwarden";
        assert!(text.contains(&format!("{line}: a tag is outside AEGIS_ENROLL_TAGS")));
        assert!(text.contains(&format!(
            "{line}: tailscale did not apply the tags, retried every poll"
        )));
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
    fn an_unapproved_exit_node_is_listed_and_is_a_finding() {
        let waiting =
            PendingApproval::new("box", "hosts/box/vpn", "gate").of_kind(ApprovalKind::ExitNode);
        let status = ControllerStatus::new(None, Vec::new()).with_pending_approvals(vec![waiting]);
        let (text, finding) = rendered(&status);
        assert!(text.contains("approval gate (hosts/box/vpn on box): the exit node wait"));
        assert_eq!(finding, Finding::Found);
    }

    #[test]
    fn unreadable_approvals_are_information_and_not_a_finding() {
        let status = ControllerStatus::new(None, Vec::new()).with_approvals_unread("offline");
        let (text, finding) = rendered(&status);
        assert!(text.contains("approvals unknown: offline"));
        assert_ne!(finding, Finding::Found);
    }

    #[test]
    fn a_status_without_drift_or_events_adds_nothing() {
        let (text, finding) = rendered(&ControllerStatus::new(None, Vec::new()));
        assert_eq!((text.trim(), finding), ("", Finding::Clean));
    }
}
