//! How `aegis.toml` errors name their line and key path.

use aegis_adapters::policy;
use aegis_application::ParseError;

/// The message of a rejected policy, as the loader prints it after the file name.
fn message(text: &str) -> String {
    let Err(error) = policy::parse(text) else {
        return "accepted".to_owned();
    };
    let line = match &error {
        ParseError::InvalidAt { line, .. } => Some(*line),
        ParseError::Renamed { line, .. }
        | ParseError::UnsupportedVersion { line, .. }
        | ParseError::InvalidValue { line, .. } => *line,
        ParseError::Invalid(_) => None,
    };
    line.map_or_else(|| error.to_string(), |line| format!("{line}: {error}"))
}

#[test]
fn a_syntax_error_has_a_line_and_no_key_path() {
    assert_eq!(
        message("tags = [\"x\"\n"),
        "1: unclosed array, expected `]`"
    );
}

#[test]
fn an_unknown_field_names_its_table_and_its_line() {
    assert_eq!(
        message("[nodes.a]\nservics = []\n"),
        "2: nodes.a: unknown field `servics`, expected one of `tags`, `routes`, `join`, `via`"
    );
}

#[test]
fn a_wrong_type_names_the_key_path_and_the_line() {
    assert_eq!(
        message("[nodes.a]\nroutes = [{ service = \"a\", port = \"x\" }]\n"),
        "2: nodes.a.routes[0].port: invalid type: string \"x\", expected u16"
    );
    assert_eq!(
        message("[updates]\npolicy = \"auto\"\n"),
        "2: updates.policy: unknown variant `auto`, expected one of `manual`, `patch`, `minor`, `major`"
    );
}

#[test]
fn a_renamed_key_names_the_old_key_and_its_line() {
    assert_eq!(
        message("\ntailnet_tags = []\n"),
        "2: `tailnet_tags` is renamed to `tags`"
    );
}

#[test]
fn an_invalid_hostname_names_the_node_key_and_its_line() {
    assert_eq!(
        message("[nodes.Monitoring]\njoin = [\"a\"]\n"),
        "1: nodes.Monitoring: name must be lower-case DNS labels"
    );
}

#[test]
fn an_invalid_tag_names_the_element_that_is_bad() {
    assert_eq!(
        message("tags = [\"tag:a\",\n  \"bad\"]\n"),
        "2: tags[1]: tailnet tag must look like `tag:<name>`"
    );
    assert_eq!(
        message("[nodes.a]\ntags = [\"bad\"]\njoin = [\"x\"]\n"),
        "2: nodes.a.tags[0]: tailnet tag must look like `tag:<name>`"
    );
}

#[test]
fn an_invalid_advertised_route_names_its_key_path() {
    assert_eq!(
        message("[nodes.a]\nadvertise_routes = [\"10.0.0.0/24\", \"10.0.0.1/24\"]\n"),
        "2: nodes.a.advertise_routes[1]: network must look like `<address>/<prefix>` with no host bits, such as 10.0.0.0/24"
    );
    assert_eq!(
        message("[nodes.a]\nadvertise_routes = [\"0.0.0.0/0\"]\n"),
        "2: nodes.a.advertise_routes[0]: a default route is advertised with `exit_node = true`, not as a route"
    );
}

#[test]
fn an_invalid_service_or_route_value_names_its_key_path() {
    assert_eq!(
        message("[nodes.a]\njoin = [\"ok\", \"Bad Name\"]\n"),
        "2: nodes.a.join[1]: forbidden character ' '"
    );
    let routes = "[nodes.a]\nroutes = [\n  { service = \"a\", port = 1 },\n  { service = \"b\", port = 0 },\n]\n";
    assert_eq!(
        message(routes),
        "4: nodes.a.routes[1].port: port must not be zero"
    );
    assert_eq!(
        message("[nodes.a]\nroutes = [{ service = \"a\", port = 1, path = \"x/\" }]\n"),
        "2: nodes.a.routes[0].path: route path must start with `/`, may not end with one and holds only letters, digits and `-_.~/`"
    );
}

#[test]
fn an_unsupported_version_is_printed_with_its_line() {
    assert_eq!(
        message("\nversion = 2\n"),
        "2: unsupported version 2: supported versions are 1"
    );
}
