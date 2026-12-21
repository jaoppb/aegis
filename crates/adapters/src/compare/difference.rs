//! How the state a host reported for a stack differs from the state the repository declares: the
//! one rule behind `aegis diff` and the diff route of the controller.

use aegis_api::version_1::{DifferenceKind, StackState as Reported, StackStatus};
use aegis_domain::StackState;

/// How `reported` differs from `wanted`.
///
/// It is [`DifferenceKind::Same`] when the host runs an active
/// stack or has purged a purged one, [`DifferenceKind::NotDeployed`] or
/// [`DifferenceKind::PurgePending`] when it reported nothing, and [`DifferenceKind::Unexpected`]
/// for any other state.
pub fn classify(wanted: StackState, reported: Option<&StackStatus>) -> DifferenceKind {
    let state = reported.map(StackStatus::state);
    match (wanted, state) {
        (StackState::Active, Some(Reported::Running))
        | (StackState::Purged, Some(Reported::Purged)) => DifferenceKind::Same,
        (StackState::Active, None) => DifferenceKind::NotDeployed,
        (StackState::Purged, None) => DifferenceKind::PurgePending,
        (_, Some(_)) => DifferenceKind::Unexpected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(state: Reported) -> StackStatus {
        StackStatus::new("hosts/box/web", state, Vec::new())
    }

    #[test]
    fn an_active_stack_that_runs_is_the_same() {
        let running = stack(Reported::Running);
        assert_eq!(
            classify(StackState::Active, Some(&running)),
            DifferenceKind::Same
        );
    }

    #[test]
    fn a_stack_the_host_did_not_report_is_not_deployed_or_pending_its_purge() {
        assert_eq!(
            classify(StackState::Active, None),
            DifferenceKind::NotDeployed
        );
        assert_eq!(
            classify(StackState::Purged, None),
            DifferenceKind::PurgePending
        );
    }

    #[test]
    fn any_other_reported_state_is_unexpected() {
        let failed = stack(Reported::Failed);
        assert_eq!(
            classify(StackState::Active, Some(&failed)),
            DifferenceKind::Unexpected
        );
        let running = stack(Reported::Running);
        assert_eq!(
            classify(StackState::Purged, Some(&running)),
            DifferenceKind::Unexpected
        );
    }
}
