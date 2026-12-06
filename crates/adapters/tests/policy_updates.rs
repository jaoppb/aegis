//! The update tables of `aegis.toml`: the stack rule, the service overrides and what they pick.

use aegis_adapters::policy;
use aegis_application::ParseError;
use aegis_domain::{ServiceName, TagName, TagNames, UpdateRule};

#[cfg(test)]
fn rejected_at(text: &str, needle: &str) -> bool {
    matches!(
        policy::parse(text),
        Err(ParseError::InvalidAt { reason, .. } | ParseError::InvalidValue { reason, .. })
            if reason.contains(needle)
    )
}

#[cfg(test)]
fn rule_of(text: &str, service: &str) -> UpdateRule {
    let found = policy::parse(text).unwrap();
    found
        .update()
        .rule_for(&ServiceName::new(service).unwrap())
        .clone()
}

#[cfg(test)]
fn newest(rule: &UpdateRule, current: &str, names: &[&str]) -> Option<String> {
    let tags: TagNames = names
        .iter()
        .map(|name| TagName::new(*name).unwrap())
        .collect();
    let current = TagName::new(current).unwrap();
    rule.newest(&current, &tags).map(ToString::to_string)
}

#[test]
fn the_stack_level_applies_to_every_service_without_its_own() {
    let text = "[updates]\npolicy = \"minor\"\n";
    let found = newest(&rule_of(text, "app"), "1.2.0", &["1.3.0", "2.0.0"]);
    assert_eq!(found.as_deref(), Some("1.3.0"));
}

#[test]
fn a_service_table_overrides_the_stack_level() {
    let text = "[updates]\npolicy = \"major\"\n[updates.services.db]\npolicy = \"patch\"\n";
    let tags = ["1.2.9", "1.3.0", "2.0.0"];
    assert_eq!(
        newest(&rule_of(text, "db"), "1.2.0", &tags).as_deref(),
        Some("1.2.9")
    );
    assert_eq!(
        newest(&rule_of(text, "app"), "1.2.0", &tags).as_deref(),
        Some("2.0.0")
    );
}

#[test]
fn a_range_and_a_tag_pattern_are_read() {
    let text = "[updates]\nrange = \"^1.2\"\ntag_pattern = \"-alpine$\"\n";
    let tags = ["1.4-alpine", "1.5", "2.0-alpine"];
    assert_eq!(
        newest(&rule_of(text, "app"), "1.2-alpine", &tags).as_deref(),
        Some("1.4-alpine")
    );
}

#[test]
fn a_range_beside_a_level_is_rejected_but_beside_manual_it_is_fine() {
    let both = "[updates]\npolicy = \"minor\"\nrange = \"^1\"\n";
    assert!(rejected_at(both, "cannot be combined"));
    assert!(policy::parse("[updates]\npolicy = \"manual\"\nrange = \"^1\"\n").is_ok());
}

#[test]
fn a_bad_range_or_pattern_or_service_name_is_rejected_at_its_line() {
    assert!(rejected_at(
        "[updates]\nrange = \"not a range\"\n",
        "semver range"
    ));
    assert!(rejected_at(
        "[updates]\ntag_pattern = \"(\"\n",
        "regular expression"
    ));
    assert!(rejected_at(
        "[updates.services.\"a b\"]\npolicy = \"patch\"\n",
        "forbidden character"
    ));
}

#[test]
fn an_unknown_key_in_a_service_update_table_is_rejected() {
    assert!(rejected_at(
        "[updates.services.db]\nevery = \"day\"\n",
        "unknown field `every`"
    ));
}

#[test]
fn the_commit_mode_defaults_to_a_pull_request_and_a_service_replaces_the_stacks() {
    use aegis_domain::CommitMode;
    let plain = rule_of("[updates]\npolicy = \"minor\"\n", "app");
    assert_eq!(plain.commit(), CommitMode::PullRequest);
    let text = "[updates]\npolicy = \"minor\"\ncommit = \"merge\"\n[updates.services.db]\npolicy = \"patch\"\n[updates.services.web]\npolicy = \"patch\"\ncommit = \"merge\"\n";
    assert_eq!(rule_of(text, "app").commit(), CommitMode::Merge);
    assert_eq!(rule_of(text, "db").commit(), CommitMode::PullRequest);
    assert_eq!(rule_of(text, "web").commit(), CommitMode::Merge);
}

#[test]
fn a_commit_mode_other_than_pr_or_merge_is_rejected_at_its_line() {
    let stack = "[updates]\npolicy = \"minor\"\ncommit = \"direct\"\n";
    assert!(rejected_at(stack, "`commit` must be"));
    let service = "[updates.services.db]\npolicy = \"minor\"\ncommit = 3\n";
    assert!(policy::parse(service).is_err());
    let number = "[updates]\ncommit = 3\n";
    assert!(rejected_at(number, "`commit` must be"));
}
