//! Drift: where the last report of a host differs from the commit git says it should run.
//!
//! It is derived from the reports the agents made, so a change made to Docker by hand shows only
//! once the next reconcile reports it.

use aegis_api::version_1::{DriftReason, Drifted, StackState, StatusReport};

/// What `report` says differs from `target`: the whole host when it reported another commit, or
/// each stack that failed or is invalid at the target commit. The stacks the target rejected are
/// not drift, because the status lists them on their own.
pub(super) fn drift_of(report: &StatusReport, target: Option<&str>) -> Vec<Drifted> {
    let host = report.host();
    let Some(target) = target else {
        return Vec::new();
    };
    if report.commit() != target {
        return vec![Drifted::new(host, DriftReason::Behind)];
    }
    let stacks = report.stacks().iter();
    let broken = stacks.filter(|stack| is_broken(stack.state()));
    let found =
        broken.map(|stack| Drifted::new(host, DriftReason::NotRunning).of_stack(stack.directory()));
    found.collect()
}

const fn is_broken(state: StackState) -> bool {
    matches!(state, StackState::Failed | StackState::Invalid)
}

#[cfg(test)]
mod tests {
    use aegis_api::version_1::StackStatus;

    use super::*;

    fn stack(directory: &str, state: StackState) -> StackStatus {
        StackStatus::new(directory, state, Vec::new())
    }

    #[test]
    fn a_host_that_reported_another_commit_is_behind() {
        let report = StatusReport::new("box", "1111111", Vec::new());
        let drift = drift_of(&report, Some("2222222"));
        assert_eq!(drift, vec![Drifted::new("box", DriftReason::Behind)]);
    }

    #[test]
    fn a_failed_or_invalid_stack_at_the_target_is_not_running() {
        let stacks = vec![
            stack("hosts/box/web", StackState::Running),
            stack("hosts/box/db", StackState::Failed),
            stack("hosts/box/old", StackState::Orphaned),
            stack("hosts/box/bad", StackState::Invalid),
        ];
        let report = StatusReport::new("box", "2222222", stacks);
        let found = drift_of(&report, Some("2222222"));
        let wanted = vec![
            Drifted::new("box", DriftReason::NotRunning).of_stack("hosts/box/db"),
            Drifted::new("box", DriftReason::NotRunning).of_stack("hosts/box/bad"),
        ];
        assert_eq!(found, wanted);
    }

    #[test]
    fn a_host_that_runs_the_target_cleanly_has_no_drift() {
        let report = StatusReport::new(
            "box",
            "2222222",
            vec![stack("hosts/box/web", StackState::Running)],
        );
        assert_eq!(drift_of(&report, Some("2222222")), Vec::<Drifted>::new());
    }
}
