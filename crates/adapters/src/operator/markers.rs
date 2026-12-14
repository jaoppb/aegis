//! `aegis markers`: the commits the agent rolled back and will not try again.

use aegis_domain::ProjectName;

use super::page::{Page, Rendered};
use crate::markers::Marker;

/// The markers of a host, one per line. Any marker is a finding: a stack is held back until the
/// repository has another commit.
#[must_use]
pub fn markers(found: &[Marker]) -> Rendered {
    let mut page = Page::default();
    if found.is_empty() {
        page.line("no commit is held back");
    }
    for marker in found {
        page.finding(format!(
            "{}  {}  {}  {}",
            marker.project(),
            marker.kind(),
            marker.commit(),
            marker.cause()
        ));
    }
    page.finish()
}

/// What `--clear` did for `project`.
#[must_use]
pub fn cleared(project: &ProjectName) -> Rendered {
    let mut page = Page::default();
    page.line(format!(
        "{project}: the agent tries its commit again at the next reconcile"
    ));
    page.finish()
}

#[cfg(test)]
mod tests {
    use aegis_domain::{CommitSha, StackName};

    use super::*;
    use crate::markers::{Cause, Kind};
    use crate::operator::Finding;

    fn marker() -> Marker {
        let project = ProjectName::for_stack(&StackName::new("web").unwrap()).unwrap();
        let commit = CommitSha::new("abcdef1").unwrap();
        Marker::new(project, commit, Kind::Rollback).because(Cause::Unhealthy)
    }

    #[test]
    fn no_marker_is_clean() {
        let page = markers(&[]);
        assert_eq!(page.finding(), Finding::Clean);
        assert_eq!(page.text(), "no commit is held back\n");
    }

    #[test]
    fn a_marker_is_a_finding_that_names_the_project_the_commit_and_the_cause() {
        let page = markers(&[marker()]);
        assert_eq!(page.finding(), Finding::Found);
        assert_eq!(
            page.text(),
            "aegis-web  rollback  abcdef1  the new containers were not healthy\n"
        );
    }
}
