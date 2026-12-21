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

/// What the controller said of the markers of one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostMarkers {
    host: String,
    held: Result<Vec<Marker>, String>,
}

impl HostMarkers {
    /// `host` holds back `markers`, which may be none.
    #[must_use]
    pub fn held<Host: Into<String>>(host: Host, markers: Vec<Marker>) -> Self {
        Self {
            host: host.into(),
            held: Ok(markers),
        }
    }

    /// The markers of `host` could not be read, for `reason`.
    #[must_use]
    pub fn unavailable<Host: Into<String>, Reason: Into<String>>(
        host: Host,
        reason: Reason,
    ) -> Self {
        Self {
            host: host.into(),
            held: Err(reason.into()),
        }
    }
}

/// The markers section of `aegis status`: each marker is a finding, a host whose markers could not
/// be read is information, and nothing is printed when no host holds a commit back.
pub(super) fn section(page: &mut Page, hosts: &[HostMarkers]) {
    let silent = hosts
        .iter()
        .all(|each| matches!(&each.held, Ok(found) if found.is_empty()));
    if silent {
        return;
    }
    page.line("markers");
    for host in hosts {
        match &host.held {
            Ok(found) => held_lines(page, &host.host, found),
            Err(reason) => page.line(format!("  {}: markers unavailable: {reason}", host.host)),
        }
    }
}

fn held_lines(page: &mut Page, host: &str, found: &[Marker]) {
    for marker in found {
        page.finding(format!(
            "  {host}  {}  {}  {}  {}",
            marker.project(),
            marker.kind(),
            marker.commit(),
            marker.cause()
        ));
    }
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
    fn the_section_says_nothing_when_no_host_holds_a_commit_back() {
        let mut page = Page::default();
        section(&mut page, &[HostMarkers::held("box", Vec::new())]);
        assert_eq!(page.finish().text(), "\n");
    }

    #[test]
    fn the_section_lists_a_marker_as_a_finding_and_an_unreadable_host_as_information() {
        let mut page = Page::default();
        let hosts = [
            HostMarkers::held("box", vec![marker()]),
            HostMarkers::unavailable("farm", "the agent is unreachable"),
        ];
        section(&mut page, &hosts);
        let rendered = page.finish();
        assert_eq!(rendered.finding(), Finding::Found);
        assert_eq!(
            rendered.text(),
            "markers\n  box  aegis-web  rollback  abcdef1  the new containers were not healthy\n  farm: markers unavailable: the agent is unreachable\n"
        );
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
