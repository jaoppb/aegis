//! The secrets a service mounts, as the compose parser reads them.

use aegis_adapters::compose;

#[test]
fn the_secrets_a_service_mounts_are_read_in_both_forms() {
    let text = "services:\n  app:\n    image: nginx\n    secrets:\n      - token\n      - source: key\n        target: id\n";
    let summary = compose::parse(text).unwrap();
    let service = summary.services().iter().next().unwrap();
    let names: Vec<String> = service.secrets().iter().map(ToString::to_string).collect();
    assert_eq!(names, ["token", "key"]);
}
