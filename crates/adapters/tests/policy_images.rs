//! The `[images]` table of `aegis.toml` and of the fleet file `aegis/aegis.toml`: the sidecar
//! images an operator pins.

use aegis_adapters::policy;
use aegis_application::ParseError;
use aegis_domain::{CommitMode, ImageRef, Line};

#[cfg(test)]
fn image(text: &str) -> ImageRef {
    ImageRef::new(text).unwrap()
}

#[cfg(test)]
fn refused_at(result: Result<impl std::fmt::Debug, ParseError>, path: &str, line: usize) {
    match result {
        Err(ParseError::InvalidValue {
            path: found,
            line: found_line,
            ..
        }) => {
            assert_eq!(found.to_string(), path);
            assert_eq!(found_line, Line::new(line));
        }
        other => panic!("expected a refused value at {path}, got {other:?}"),
    }
}

#[test]
fn a_stack_without_images_pins_nothing() {
    assert!(policy::parse("").unwrap().images().is_empty());
}

#[test]
fn a_stack_pins_each_sidecar_image_on_its_own() {
    let text = "[images]\ncaddy = \"caddy:2.12.0\"\n";
    let found = policy::parse(text).unwrap();
    assert_eq!(found.images().caddy(), Some(&image("caddy:2.12.0")));
    assert_eq!(found.images().tailscale(), None);
}

#[test]
fn a_stack_may_pin_both_images_next_to_its_other_tables() {
    let text = "[images]\ntailscale = \"tailscale/tailscale:v1.90.0\"\ncaddy = \"caddy:2.12.0\"\n\n[updates]\npolicy = \"minor\"\n";
    let found = policy::parse(text).unwrap();
    assert_eq!(
        found.images().tailscale(),
        Some(&image("tailscale/tailscale:v1.90.0"))
    );
    assert_eq!(found.images().caddy(), Some(&image("caddy:2.12.0")));
}

#[test]
fn an_image_that_names_no_tag_is_refused_at_its_line() {
    let text = "[images]\ncaddy = \"caddy:latest\"\n";
    refused_at(policy::parse(text), "images.caddy", 2);
}

#[test]
fn an_unknown_image_key_is_refused() {
    let text = "[images]\nnginx = \"nginx:1.27\"\n";
    assert!(policy::parse(text).is_err());
}

#[test]
fn the_fleet_file_pins_the_images_of_the_whole_fleet() {
    let text = "[images]\ntailscale = \"tailscale/tailscale:v1.90.0\"\n";
    let found = policy::parse_fleet(text).unwrap();
    assert_eq!(
        found.tailscale(),
        Some(&image("tailscale/tailscale:v1.90.0"))
    );
    assert_eq!(found.caddy(), None);
}

#[test]
fn an_empty_fleet_file_pins_nothing() {
    assert!(policy::parse_fleet("").unwrap().is_empty());
}

#[test]
fn the_fleet_file_holds_nothing_but_images() {
    assert!(policy::parse_fleet("tags = [\"tag:app\"]\n").is_err());
    assert!(policy::parse_fleet("[images]\nplex = \"plex:1\"\n").is_err());
}

#[test]
fn a_fleet_image_without_a_tag_is_refused_at_its_line() {
    let text = "[images]\ntailscale = \"tailscale/tailscale\"\n";
    refused_at(policy::parse_fleet(text), "images.tailscale", 2);
}

#[test]
fn a_stack_has_no_update_rule_for_its_images_unless_it_writes_one() {
    let found = policy::parse("[images]\ncaddy = \"caddy:2.12.0\"\n").unwrap();
    assert!(found.pinned().updates().is_manual());
}

#[test]
fn an_images_updates_table_sets_the_rule_of_the_pins_of_its_file() {
    let text = "[images]\ncaddy = \"caddy:2.12.0\"\n\n[images.updates]\npolicy = \"minor\"\ncommit = \"merge\"\n";
    let found = policy::parse(text).unwrap();
    assert!(!found.pinned().updates().is_manual());
    assert_eq!(found.pinned().updates().commit(), CommitMode::Merge);
}

#[test]
fn the_fleet_file_takes_an_images_updates_table_too() {
    let text = "[images]\ntailscale = \"tailscale/tailscale:v1.90.0\"\n\n[images.updates]\nrange = \"^1.90\"\n";
    let pins = policy::parse_fleet(text).unwrap();
    assert!(!pins.updates().is_manual());
}

#[test]
fn an_unknown_key_of_images_updates_is_refused() {
    let text = "[images.updates]\npolicy = \"minor\"\nweekly = true\n";
    assert!(policy::parse_fleet(text).is_err());
}

#[test]
fn a_bad_commit_of_images_updates_is_refused_at_its_line() {
    let text = "[images]\ncaddy = \"caddy:2.12.0\"\n\n[images.updates]\npolicy = \"minor\"\ncommit = \"yolo\"\n";
    refused_at(policy::parse(text), "images.updates.commit", 6);
}
