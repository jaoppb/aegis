//! `aegis updates`: the newer images the controller found at its last look at the registries.

use aegis_api::version_1::{BumpKind, ServiceUpdate, StackBumped, UpdateKind, UpdatesStatus};

use super::page::{Page, Rendered};

/// What the controller found.
///
/// A newer tag, a moved digest, a registry that could not answer and a bump that did not reach
/// git are findings; a controller that has not looked yet, an unpinned image, a service that is
/// not checked and a pull request that was opened are not.
#[must_use]
pub fn updates(status: &UpdatesStatus) -> Rendered {
    let mut page = Page::default();
    match status.seconds_ago() {
        Some(seconds) => page.line(format!("looked at the registries {seconds}s ago")),
        None => page.line("the controller has not looked at the registries yet"),
    }
    for service in status.services() {
        service_line(&mut page, service);
    }
    for bump in status.bumps() {
        bump_line(&mut page, bump);
    }
    page.finish()
}

fn bump_line(page: &mut Page, bump: &StackBumped) {
    let what = match bump.kind() {
        BumpKind::Proposed => "pull request open",
        BumpKind::Merging => "pull request open, merges itself when its checks pass",
        BumpKind::Merged => "pull request merged",
        BumpKind::CommitFailed => "newer images not put into git",
    };
    let text = format!(
        "{}/{}  {what}: {}",
        bump.host(),
        bump.stack(),
        bump.detail()
    );
    page.flag(bump.kind() == BumpKind::CommitFailed, text);
}

fn service_line(page: &mut Page, service: &ServiceUpdate) {
    let site = service.site();
    let place = format!("{}/{}/{}", site.host(), site.stack(), site.service());
    let image = service.image().unwrap_or("(no image)");
    let outcome = service.outcome();
    let detail = outcome
        .detail()
        .map_or_else(String::new, |text| format!(": {text}"));
    let text = format!("{place}  {image}  {}{detail}", describe(outcome.kind()));
    page.flag(is_finding(outcome.kind()), text);
}

const fn is_finding(kind: UpdateKind) -> bool {
    matches!(
        kind,
        UpdateKind::NewerTag | UpdateKind::DigestChanged | UpdateKind::Failed
    )
}

const fn describe(kind: UpdateKind) -> &'static str {
    match kind {
        UpdateKind::Manual => "manual",
        UpdateKind::Built => "built here, not checked",
        UpdateKind::Skipped => "not checked",
        UpdateKind::UpToDate => "up to date",
        UpdateKind::NewerTag => "newer tag",
        UpdateKind::DigestChanged => "digest changed",
        UpdateKind::Unpinned => "no digest pinned, the tag is now",
        UpdateKind::Failed => "could not be checked",
    }
}

#[cfg(test)]
mod tests {
    use aegis_api::version_1::{UpdateOutcome, UpdateSite};

    use super::*;
    use crate::operator::page::Finding;

    fn service(kind: UpdateKind, detail: Option<&str>) -> ServiceUpdate {
        let outcome = detail.map_or_else(
            || UpdateOutcome::new(kind),
            |text| UpdateOutcome::new(kind).with_detail(text),
        );
        let site = UpdateSite::new("h", "web", "app");
        ServiceUpdate::new(site, Some("nginx:1.27.0".to_owned()), outcome)
    }

    #[test]
    fn before_the_first_look_nothing_is_found() {
        let shown = updates(&UpdatesStatus::not_yet());
        assert_eq!(shown.finding(), Finding::Clean);
        assert!(shown.text().contains("has not looked"));
    }

    #[test]
    fn a_newer_tag_is_a_finding_with_its_tag() {
        let found = vec![service(UpdateKind::NewerTag, Some("1.28.0"))];
        let shown = updates(&UpdatesStatus::new(60, found));
        assert_eq!(shown.finding(), Finding::Found);
        assert!(
            shown
                .text()
                .contains("h/web/app  nginx:1.27.0  newer tag: 1.28.0")
        );
        assert!(shown.text().starts_with("looked at the registries 60s ago"));
    }

    #[test]
    fn up_to_date_manual_and_unpinned_are_clean_but_failed_is_not() {
        let clean = [UpdateKind::UpToDate, UpdateKind::Manual, UpdateKind::Built];
        let found: Vec<ServiceUpdate> = clean.iter().map(|kind| service(*kind, None)).collect();
        assert_eq!(
            updates(&UpdatesStatus::new(1, found)).finding(),
            Finding::Clean
        );
        let unpinned = vec![service(UpdateKind::Unpinned, Some("sha256:aa"))];
        assert_eq!(
            updates(&UpdatesStatus::new(1, unpinned)).finding(),
            Finding::Clean
        );
        let failed = vec![service(
            UpdateKind::Failed,
            Some("the registry is unreachable"),
        )];
        assert_eq!(
            updates(&UpdatesStatus::new(1, failed)).finding(),
            Finding::Found
        );
    }

    #[test]
    fn a_bump_shows_its_pull_request_and_only_a_failed_one_is_a_finding() {
        let open =
            StackBumped::new("h", "web", BumpKind::Merging).with_detail("https://forge/pull/3");
        let shown = updates(&UpdatesStatus::new(1, vec![]).with_bumps(vec![open]));
        assert_eq!(shown.finding(), Finding::Clean);
        assert!(
            shown
                .text()
                .contains("h/web  pull request open, merges itself")
        );
        assert!(shown.text().contains("https://forge/pull/3"));
        let failed =
            StackBumped::new("h", "web", BumpKind::CommitFailed).with_detail("push refused");
        let shown = updates(&UpdatesStatus::new(1, vec![]).with_bumps(vec![failed]));
        assert_eq!(shown.finding(), Finding::Found);
    }
}
