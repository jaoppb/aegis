//! The YAML and TOML parsers, on their own.

use aegis_adapters::{HostValues, compose, policy};
use aegis_application::ParseError;
use aegis_domain::{
    Access, Line, Mount, Networking, PathHandling, ServiceName, StackState, TailnetNode,
    UpdatePolicy, ValueError,
};

fn first_mount(mount: &str) -> Result<Mount, ParseError> {
    let text = format!("services:\n  app:\n    volumes:\n      - {mount}\n");
    let summary = compose::parse(&text)?;
    let service = summary.services().iter().next();
    let found = service.and_then(|service| service.mounts().iter().next().cloned());
    found.ok_or_else(|| ParseError::Invalid("no mount".to_owned()))
}

#[test]
fn an_empty_document_is_an_empty_compose_file() {
    assert_eq!(compose::parse("").unwrap().services().len(), 0);
}

#[test]
fn malformed_yaml_is_invalid() {
    assert!(matches!(
        compose::parse("services: [x"),
        Err(ParseError::InvalidAt { .. } | ParseError::Invalid(_))
    ));
}

#[test]
fn a_short_mount_of_an_absolute_source_is_a_host_path() {
    assert!(matches!(
        first_mount("/srv/a:/a").unwrap(),
        Mount::HostPath { .. }
    ));
}

#[test]
fn a_short_mount_of_a_dotted_source_is_relative() {
    let mount = first_mount("./a:/a:ro").unwrap();
    assert!(matches!(
        mount,
        Mount::Relative {
            access: Access::ReadOnly,
            ..
        }
    ));
}

#[test]
fn a_short_mount_of_a_bare_source_is_a_named_volume() {
    let mount = first_mount("data:/a:rw").unwrap();
    assert!(matches!(
        mount,
        Mount::Named {
            access: Access::ReadWrite,
            ..
        }
    ));
}

#[test]
fn a_short_mount_of_a_target_only_is_anonymous() {
    assert!(matches!(
        first_mount("/a").unwrap(),
        Mount::Anonymous { .. }
    ));
}

#[test]
fn short_mount_options_are_searched_for_ro() {
    let mount = first_mount("data:/a:z,ro").unwrap();
    assert!(matches!(
        mount,
        Mount::Named {
            access: Access::ReadOnly,
            ..
        }
    ));
}

#[test]
fn a_relative_mount_may_not_leave_the_stack() {
    assert!(first_mount("../secret:/a").is_err());
}

#[test]
fn a_mount_target_must_be_absolute() {
    let error = ValueError::NotAbsolute.to_string();
    assert!(
        first_mount("data:relative")
            .unwrap_err()
            .to_string()
            .contains(&error)
    );
}

#[test]
fn unsupported_mount_types_are_rejected() {
    let text = "services:\n  app:\n    volumes:\n      - type: npipe\n        target: /a\n";
    assert!(compose::parse(text).is_err());
}

#[test]
fn unrelated_compose_keys_are_ignored() {
    let text =
        "name: demo\nservices:\n  app:\n    image: x\n    ports: ['1:1']\n    healthcheck: {}\n";
    assert_eq!(compose::parse(text).unwrap().services().len(), 1);
}

#[test]
fn an_empty_policy_is_the_default() {
    assert_eq!(
        policy::parse("").unwrap(),
        aegis_domain::StackPolicy::default()
    );
}

#[test]
fn the_state_is_read() {
    assert_eq!(
        policy::parse("[lifecycle]\nstate = \"purged\"")
            .unwrap()
            .state(),
        StackState::Purged
    );
}

fn rejected_at(text: &str, needle: &str) -> bool {
    matches!(
        policy::parse(text),
        Err(ParseError::InvalidAt { reason, .. } | ParseError::InvalidValue { reason, .. })
            if reason.contains(needle)
    )
}

fn is_hint(text: &str, old: &str, new: &str) -> bool {
    matches!(
        policy::parse(text),
        Err(ParseError::Renamed { old: found_old, new: found_new, line: Some(_) })
            if found_old == old && found_new == new
    )
}

#[test]
fn an_unknown_top_level_key_is_rejected_with_its_line() {
    assert!(rejected_at("colour = 1", "unknown field `colour`"));
}

fn unsupported(text: &str) -> Option<(String, String, Option<Line>)> {
    match policy::parse(text) {
        Err(ParseError::UnsupportedVersion {
            found,
            supported,
            line,
        }) => Some((found, supported, line)),
        _ => None,
    }
}

#[test]
fn version_one_parses_like_a_missing_version() {
    let body = "tags = [\"tag:app\"]\n[nodes.web]\nroutes = [{ service = \"web\", port = 80 }]\n";
    let with = policy::parse(&format!("version = 1\n{body}")).unwrap();
    assert_eq!(with, policy::parse(body).unwrap());
}

#[test]
fn a_file_with_only_a_version_is_an_empty_policy() {
    assert_eq!(
        policy::parse("version = 1").unwrap(),
        policy::parse("").unwrap()
    );
}

#[test]
fn a_version_other_than_one_names_the_supported_versions() {
    for text in [
        "version = 0",
        "version = 2",
        "version = -1",
        "version = 4294967297",
        "version = 0x2",
        "version = 0b10",
    ] {
        let (found, supported, _) = unsupported(text).unwrap();
        assert_eq!(found, text.trim_start_matches("version = "));
        assert_eq!(supported, "1");
    }
}

#[test]
fn a_version_written_in_another_radix_is_read_by_its_value() {
    for text in ["version = 0x1", "version = 0o1", "version = 0b1"] {
        assert_eq!(policy::parse(text).unwrap(), policy::parse("").unwrap());
    }
}

#[test]
fn a_version_that_is_not_an_integer_is_unsupported() {
    for (text, written) in [
        ("version = \"1\"", "\"1\""),
        ("version = 1.0", "1.0"),
        ("version = true", "true"),
    ] {
        let (found, supported, _) = unsupported(text).unwrap();
        assert_eq!((found.as_str(), supported.as_str()), (written, "1"));
    }
}

#[test]
fn the_unsupported_version_names_the_line_of_its_key() {
    let (_, _, line) = unsupported("\n\nversion = 2\n").unwrap();
    assert_eq!(line, Line::new(3));
}

#[test]
fn an_unsupported_version_wins_over_an_unknown_key() {
    assert!(unsupported("version = 2\ncolour = 1\n").is_some());
}

#[test]
fn a_supported_version_keeps_the_line_of_a_later_unknown_key() {
    assert!(rejected_at(
        "version = 1\ncolour = 1\n",
        "unknown field `colour`"
    ));
    let found = policy::parse("version = 1\ncolour = 1\n");
    assert!(matches!(found, Err(ParseError::InvalidAt { line, .. }) if Some(line) == Line::new(2)));
}

#[test]
fn the_unsupported_version_message_names_the_supported_versions() {
    let message = policy::parse("version = 2").unwrap_err().to_string();
    assert_eq!(message, "unsupported version 2: supported versions are 1");
}

#[test]
fn a_misplaced_version_is_an_unknown_key_of_its_table() {
    assert!(rejected_at(
        "[nodes.a]\nversion = 1\n",
        "unknown field `version`"
    ));
}

#[cfg(test)]
fn node_of(text: &str) -> TailnetNode {
    policy::parse(text).unwrap().nodes().as_slice()[0].clone()
}

#[test]
fn a_node_is_keyed_by_its_hostname_and_lists_the_services_that_join_it() {
    let found = policy::parse("[nodes.sharefile]\njoin = [\"nfs\", \"timemachine\"]\n").unwrap();
    let node = &found.nodes().as_slice()[0];
    assert_eq!(node.hostname().as_str(), "sharefile");
    let joined: Vec<&str> = node.join().iter().map(ServiceName::as_str).collect();
    assert_eq!(joined, ["nfs", "timemachine"]);
    assert!(node.routes().is_empty());
}

#[test]
fn a_route_defaults_to_the_root_path_and_keeps_the_prefix() {
    let node = node_of("[nodes.web]\nroutes = [{ service = \"web\", port = 80 }]\n");
    let route = &node.routes().as_slice()[0];
    assert_eq!(route.path().as_str(), "/");
    assert_eq!(route.service().as_str(), "web");
    assert_eq!(route.port().get(), 80);
    assert_eq!(route.handling(), PathHandling::Keep);
}

#[test]
fn a_route_may_strip_its_prefix() {
    let text = "[nodes.m]\nroutes = [{ path = \"/p\", service = \"p\", port = 9090, strip_prefix = true }]\n";
    let route = node_of(text).routes().as_slice()[0].clone();
    assert_eq!(route.path().as_str(), "/p");
    assert_eq!(route.handling(), PathHandling::Strip);
}

#[test]
fn a_stack_may_declare_several_nodes_with_several_routes_and_services() {
    let text = "[nodes.a]\nroutes = [{ path = \"/x\", service = \"x\", port = 1 }, { path = \"/y\", service = \"y\", port = 2 }]\n[nodes.b]\njoin = [\"z\"]\n";
    let found = policy::parse(text).unwrap();
    let names: Vec<&str> = found
        .nodes()
        .iter()
        .map(|node| node.hostname().as_str())
        .collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(found.nodes().as_slice()[0].routes().len(), 2);
}

#[test]
fn a_node_may_have_both_routes_and_services() {
    let text = "[nodes.a]\njoin = [\"nfs\"]\nroutes = [{ service = \"w\", port = 80 }]\n";
    let node = node_of(text);
    assert_eq!(node.join().len(), 1);
    assert_eq!(node.routes().len(), 1);
}

#[test]
fn a_policy_without_nodes_has_none() {
    assert!(
        policy::parse("tags = [\"tag:app\"]")
            .unwrap()
            .nodes()
            .is_empty()
    );
}

#[test]
fn each_old_key_fails_with_a_hint_naming_its_replacement() {
    assert!(is_hint(
        "tailnet_tags = [\"tag:app\"]\n",
        "tailnet_tags",
        "`tags`"
    ));
    assert!(is_hint(
        "state = \"purged\"\n",
        "state",
        "`state` under `[lifecycle]`"
    ));
    assert!(is_hint(
        "update = \"manual\"\n",
        "update",
        "`policy` under `[updates]`"
    ));
    assert!(is_hint(
        "[nodes.a]\nservices = [\"x\"]\n",
        "nodes.a.services",
        "`join`"
    ));
}

#[test]
fn the_old_expose_and_node_keys_point_at_the_ordered_steps() {
    for text in [
        "[expose]\nservice = \"web\"\nport = 80\n",
        "[node]\nservice = \"nfs\"\n",
    ] {
        let message = policy::parse(text).err().map(|error| error.to_string());
        let message = message.unwrap_or_default();
        assert!(message.contains("is renamed to"), "{message}");
        assert!(message.contains("docs/exposure.md#moving-from-expose-and-node"));
    }
}

#[test]
fn the_hint_names_the_line_of_the_old_key() {
    let found = policy::parse("\n\ntailnet_tags = []\n");
    let line = match found {
        Err(ParseError::Renamed { line, .. }) => line.map(|line| line.to_string()),
        _ => None,
    };
    assert_eq!(line, Some("3".to_owned()));
}

#[test]
fn an_unknown_key_under_a_node_is_rejected() {
    assert!(rejected_at(
        "[nodes.a]\njoin = [\"x\"]\nport = 2049\n",
        "unknown field `port`",
    ));
}

#[test]
fn an_unknown_key_in_a_route_is_rejected() {
    let text = "[nodes.a]\nroutes = [{ service = \"w\", port = 80, host = \"x\" }]\n";
    assert!(rejected_at(text, "unknown field `host`"));
}

#[test]
fn an_unknown_key_in_lifecycle_or_updates_is_rejected() {
    assert!(rejected_at(
        "[lifecycle]\nmode = \"x\"\n",
        "unknown field `mode`"
    ));
    assert!(rejected_at(
        "[updates]\nevery = \"day\"\n",
        "unknown field `every`"
    ));
}

#[test]
fn the_new_keys_parse() {
    let text = "tags = [\"tag:app\"]\n[lifecycle]\nstate = \"purged\"\n[updates]\npolicy = \"manual\"\n[nodes.a]\njoin = [\"nfs\"]\n";
    let found = policy::parse(text).unwrap();
    assert_eq!(found.tags().len(), 1);
    assert_eq!(found.state(), StackState::Purged);
    assert_eq!(found.update(), UpdatePolicy::Manual);
    assert_eq!(found.nodes().as_slice()[0].join().len(), 1);
}

#[test]
fn a_node_may_set_its_own_tags_and_another_inherits() {
    let text = "tags = [\"tag:app\"]\n[nodes.a]\ntags = [\"tag:web\"]\njoin = [\"nfs\"]\n[nodes.b]\njoin = [\"smb\"]\n";
    let found = policy::parse(text).unwrap();
    let nodes = found.nodes().as_slice();
    assert_eq!(
        nodes[0].own_tags().unwrap().as_slice()[0].as_str(),
        "tag:web"
    );
    assert_eq!(nodes[1].own_tags(), None);
    assert_eq!(found.effective_tags(&nodes[1]), found.tags());
}

#[test]
fn an_empty_tags_list_on_a_node_stays_empty_instead_of_inheriting() {
    let found =
        policy::parse("tags = [\"tag:app\"]\n[nodes.a]\ntags = []\njoin = [\"nfs\"]\n").unwrap();
    let node = &found.nodes().as_slice()[0];
    assert!(found.effective_tags(node).is_empty());
}

#[test]
fn a_node_tag_that_is_not_a_tag_is_rejected() {
    let text = "[nodes.a]\ntags = [\"web\"]\njoin = [\"nfs\"]\n";
    assert!(policy::parse(text).is_err());
}

#[test]
fn an_empty_file_means_no_nodes_active_and_manual() {
    for text in ["", "\n# nothing\n", "[lifecycle]\n[updates]\n"] {
        let found = policy::parse(text).unwrap();
        assert!(found.nodes().is_empty(), "{text:?}");
        assert!(found.tags().is_empty());
        assert_eq!(found.state(), StackState::Active);
        assert_eq!(found.update(), UpdatePolicy::Manual);
    }
}

#[test]
fn a_node_hostname_must_be_a_dns_label() {
    for key in ["Web_App", "\"\"", "a.b"] {
        let text = format!("[nodes.{key}]\njoin = [\"x\"]\n");
        assert!(policy::parse(&text).is_err(), "{key}");
    }
}

#[test]
fn a_route_needs_a_service_a_port_and_a_literal_path() {
    for routes in [
        "{ port = 80 }",
        "{ service = \"w\" }",
        "{ service = \"w\", port = 0 }",
        "{ service = \"w\", port = 80, path = \"grafana\" }",
        "{ service = \"w\", port = 80, path = \"/a/*\" }",
        "{ service = \"w\", port = 80, path = \"/a/\" }",
    ] {
        let text = format!("[nodes.a]\nroutes = [{routes}]\n");
        assert!(policy::parse(&text).is_err(), "{routes}");
    }
}

#[test]
fn a_service_that_sets_its_own_network_is_noticed() {
    for key in [
        "network_mode: host",
        "networks: [back]",
        "ports: ['1:1']",
        "hostname: nfs",
    ] {
        let text = format!("services:\n  nfs:\n    image: x\n    {key}\n");
        let parsed = compose::parse(&text).unwrap();
        assert_eq!(
            parsed.services().as_slice()[0].networking(),
            Networking::Own
        );
    }
    let plain = compose::parse("services:\n  nfs:\n    image: x\n").unwrap();
    assert_eq!(
        plain.services().as_slice()[0].networking(),
        Networking::Default
    );
}

#[test]
fn an_invalid_value_is_an_error_without_a_hint() {
    for text in [
        "[lifecycle]\nstate = \"gone\"",
        "[updates]\npolicy = \"auto\"",
        "tags = [\"nope\"]",
        "[nodes.web]\nroutes = [{ service = \"web\", port = 0 }]",
    ] {
        assert!(
            matches!(
                policy::parse(text),
                Err(ParseError::Invalid(_)
                    | ParseError::InvalidAt { .. }
                    | ParseError::InvalidValue { .. })
            ),
            "{text}"
        );
    }
}

#[test]
fn malformed_toml_is_invalid() {
    assert!(matches!(
        policy::parse("= ="),
        Err(ParseError::InvalidAt { .. })
    ));
}

#[test]
fn malformed_toml_reports_its_line() {
    let Err(ParseError::InvalidAt { line, .. }) = policy::parse("tags = []\n= =") else {
        panic!("expected a located error");
    };
    assert_eq!(line.to_string(), "2");
}

#[test]
fn file_references_are_collected() {
    let text = "include:\n  - ./a.yaml\n  - path: [./b.yaml, ./c.yaml]\nservices:\n  app:\n    extends:\n      file: ./base.yaml\n      service: base\n  other:\n    extends: app\nconfigs:\n  conf:\n    file: ./conf.toml\nsecrets:\n  key:\n    file: ./key.yaml\n  env:\n    environment: HOME\n";
    let summary = compose::parse(text).unwrap();
    let referenced: Vec<&str> = summary
        .referenced_files()
        .iter()
        .map(|file| file.path().as_str())
        .collect();
    assert_eq!(
        referenced,
        [
            "./conf.toml",
            "./a.yaml",
            "./b.yaml",
            "./c.yaml",
            "./base.yaml"
        ]
    );
    let secrets: Vec<&str> = summary
        .secret_files()
        .iter()
        .map(|file| file.path().as_str())
        .collect();
    assert_eq!(secrets, ["./key.yaml"]);
}

#[test]
fn build_contexts_may_escape_the_stack_for_validation_to_report() {
    let text = "services:\n  app:\n    build:\n      context: ../shared\n      dockerfile: /abs/Dockerfile\n";
    let summary = compose::parse(text).unwrap();
    let build = summary.services().as_slice()[0].source().build().unwrap();
    assert!(build.context_inside_stack().is_none());
    assert!(build.dockerfile_escapes());
}

#[test]
fn remote_build_contexts_are_rejected() {
    for context in [
        "https://example.com/repo.git",
        "git@example.com:org/repo.git",
        "github.com/org/repo",
    ] {
        let text = format!("services:\n  app:\n    build: {context}\n");
        assert!(
            matches!(compose::parse(&text), Err(ParseError::Invalid(_))),
            "{context}"
        );
    }
}

#[test]
fn interpolated_paths_are_rejected() {
    for mount in ["/srv/${DIR}/x:/a", "./${DIR}:/a"] {
        let error = first_mount(mount).unwrap_err().to_string();
        assert!(
            error.contains(&ValueError::Interpolation.to_string()),
            "{mount}: {error}"
        );
    }
}

#[test]
fn a_bind_mount_needs_a_source() {
    let text = "services:\n  app:\n    volumes:\n      - type: bind\n        target: /a\n";
    assert!(
        matches!(compose::parse(text), Err(ParseError::Invalid(reason)) if reason.contains("needs a source"))
    );
}

#[test]
fn a_local_context_that_looks_like_a_host_is_still_a_path() {
    let text = "services:\n  app:\n    build: ./github.com/x\n";
    assert_eq!(
        compose::parse(text).unwrap().services().as_slice()[0]
            .source()
            .build()
            .unwrap()
            .context()
            .as_str(),
        "./github.com/x"
    );
}

#[test]
fn an_empty_image_is_rejected() {
    let text = "services:\n  app:\n    image: ''\n";
    assert!(matches!(
        compose::parse(text),
        Err(ParseError::Invalid(reason)) if reason.contains("value is empty")
    ));
}

fn extra_contexts(entries: &str) -> Option<Vec<String>> {
    let text = format!(
        "services:\n  app:\n    build:\n      context: ./app\n      additional_contexts:{entries}\n"
    );
    let summary = compose::parse(&text).ok()?;
    let service = summary.services().iter().next()?;
    let extra = service.source().build()?.additional_contexts().iter();
    Some(extra.map(|path| path.as_str().to_owned()).collect())
}

#[test]
fn additional_contexts_in_list_form_keep_their_paths() {
    let found = extra_contexts("\n        - shared=../shared\n        - ./bare\n");
    assert_eq!(found.unwrap(), ["../shared", "./bare"]);
}

#[test]
fn additional_contexts_that_are_not_paths_are_skipped() {
    let entries = "\n        a: service:web\n        b: git@host:repo.git\n        c: github.com/x/y\n        d: docker-image://alpine\n        e: ./sub\n";
    assert_eq!(extra_contexts(entries).unwrap(), ["./sub"]);
}

#[test]
fn home_directory_paths_are_rejected_everywhere_a_path_is_read() {
    let cases = [
        "services:\n  a:\n    env_file: ~/.env\n",
        "secrets:\n  k:\n    file: ~/.ssh/id_rsa\n",
        "configs:\n  k:\n    file: ~/c\n",
        "services:\n  a:\n    volumes:\n      - type: bind\n        source: ~/data\n        target: /d\n",
    ];
    for text in cases {
        assert!(compose::parse(text).is_err(), "{text}");
    }
}

#[test]
fn a_home_directory_build_context_escapes_the_stack() {
    let summary = compose::parse("services:\n  a:\n    build: ~/app\n").unwrap();
    let build = summary.services().as_slice()[0].source().build().unwrap();
    assert!(build.context_inside_stack().is_none());
}

#[test]
fn a_named_volume_may_not_bind_a_relative_or_home_device() {
    for device in ["./data", "../..", "~/x", "data", "2024"] {
        let text = format!(
            "volumes:\n  v:\n    driver_opts:\n      type: none\n      o: bind\n      device: {device}\n"
        );
        assert!(compose::parse(&text).is_err(), "{device}");
    }
}

#[test]
fn a_named_volume_may_bind_an_absolute_device_or_have_no_options() {
    let text = "volumes:\n  v:\n    driver_opts:\n      type: none\n      o: bind\n      device: /srv/data\n  w:\n  x: {}\n";
    assert_eq!(compose::parse(text).unwrap().volumes().len(), 3);
}

#[test]
fn a_device_that_is_not_a_bind_is_left_alone() {
    let nfs = "volumes:\n  v:\n    driver_opts:\n      type: nfs\n      o: addr=10.0.0.1\n      device: \":/export\"\n";
    assert_eq!(compose::parse(nfs).unwrap().volumes().len(), 1);
}

#[test]
fn merge_keys_are_applied_before_the_rules_see_the_file() {
    let text = "x-base: &base\n  volumes:\n    - ./data:/data\nservices:\n  app:\n    <<: *base\n    image: a\n";
    let summary = compose::parse(text).unwrap();
    let service = &summary.services().as_slice()[0];
    assert!(matches!(
        &service.mounts().as_slice()[0],
        Mount::Relative { .. }
    ));
    let volume = "x-vol: &v\n  driver_opts: {type: none, o: bind, device: ./data}\nvolumes:\n  d:\n    <<: *v\n";
    assert!(compose::parse(volume).is_err());
}

#[test]
fn chained_merge_keys_are_refused_rather_than_silently_dropped() {
    let service = "x-b: &b\n  volumes: [\"./data:/data\"]\nx-a: &a\n  <<: *b\n  image: alpine\nservices:\n  app:\n    <<: *a\n";
    assert!(compose::parse(service).is_err());
    let options = "x-d: &d {type: none, o: bind, device: ./x}\nx-b: &b\n  <<: *d\nvolumes:\n  data:\n    driver_opts:\n      <<: *b\n";
    assert!(compose::parse(options).is_err());
}

#[test]
fn a_bind_needs_only_one_of_type_none_or_o_bind_to_be_checked() {
    for opts in ["{o: bind, device: ./x}", "{type: none, device: ./x}"] {
        let text = format!("volumes:\n  v:\n    driver_opts: {opts}\n");
        assert!(compose::parse(&text).is_err(), "{opts}");
    }
    let bare = "volumes:\n  v:\n    driver_opts: {type: none, o: bind}\n";
    assert!(compose::parse(bare).is_ok());
}

fn rejection(text: &str) -> String {
    let error = compose::parse(text).err();
    error.map(|error| error.to_string()).unwrap_or_default()
}

#[test]
fn a_merge_key_inside_a_tagged_node_is_refused() {
    let text = "x-a: &a\n  image: alpine\nservices:\n  app: !override\n    <<: *a\n    volumes: ['./data:/data']\n";
    assert!(rejection(text).contains("`services.app`"));
}

#[test]
fn a_tagged_merge_key_is_refused() {
    let text = "x-a: &a\n  volumes: ['./data:/data']\nservices:\n  app:\n    image: x\n    !custom <<: *a\n";
    assert!(rejection(text).contains("`services.app.<<`"));
}

#[test]
fn every_yaml_tag_is_refused_with_its_path() {
    for tag in ["!reset", "!override", "!custom"] {
        let text = format!("services:\n  app:\n    image: x\n    ports: {tag} []\n");
        assert!(rejection(&text).contains("`services.app.ports`"), "{tag}");
    }
}

#[test]
fn a_tag_inside_an_anchor_is_refused() {
    let text = "x-a: &a !reset\n  image: x\nservices:\n  app:\n    <<: *a\n";
    assert!(rejection(text).contains("`x-a`"));
}

const REFUSED: &[(&str, &str)] = &[
    (
        "services:\n  app:\n    label_file: /etc/labels\n",
        "services.app.label_file",
    ),
    (
        "services:\n  app:\n    nonsense: 1\n",
        "services.app.nonsense",
    ),
    (
        "services:\n  app:\n    build: {context: ., ssh: [default]}\n",
        "services.app.build.ssh",
    ),
    (
        "services:\n  app:\n    build: {context: ., cache_to: ['type=local,dest=/x']}\n",
        "services.app.build.cache_to",
    ),
    (
        "services:\n  app:\n    volumes: [{type: bind, source: ./a, target: /a, flavour: x}]\n",
        "services.app.volumes[0].flavour",
    ),
    (
        "services:\n  app:\n    env_file: [{path: a.env, other: 1}]\n",
        "services.app.env_file[0].other",
    ),
    (
        "volumes:\n  v:\n    driver_opts: {}\n    mystery: 1\n",
        "volumes.v.mystery",
    ),
    (
        "secrets:\n  s:\n    file: a\n    mystery: 1\n",
        "secrets.s.mystery",
    ),
    ("mystery: 1\nservices: {}\n", "mystery"),
    (
        "include:\n  - path: a.yaml\n    env_file: .env\n",
        "include[0].env_file",
    ),
    (
        "services:\n  app:\n    provider: {type: x}\n",
        "services.app.provider",
    ),
    (
        "services:\n  app:\n    build: {context: ., cache_from: ['type=local,src=/x']}\n",
        "services.app.build.cache_from",
    ),
    (
        "services:\n  app:\n    secrets: [{source: s, bogus: 1}]\n",
        "services.app.secrets[0].bogus",
    ),
    (
        "services:\n  app:\n    configs: [{source: s, bogus: 1}]\n",
        "services.app.configs[0].bogus",
    ),
    (
        "services:\n  app:\n    build: {context: ., secrets: [{source: s, bogus: 1}]}\n",
        "services.app.build.secrets[0].bogus",
    ),
    (
        "services:\n  app:\n    networks: {n: {bogus: 1}}\n",
        "services.app.networks.n.bogus",
    ),
    ("networks:\n  n:\n    bogus: 1\n", "networks.n.bogus"),
    (
        "services:\n  app:\n    volumes: [{type: bind, source: ./a, target: /a, bind: {bogus: 1}}]\n",
        "services.app.volumes[0].bind.bogus",
    ),
    (
        "services:\n  app:\n    volumes: [{type: volume, source: v, target: /a, volume: {bogus: 1}}]\n",
        "services.app.volumes[0].volume.bogus",
    ),
    (
        "services:\n  app:\n    volumes: [{type: tmpfs, target: /a, tmpfs: {bogus: 1}}]\n",
        "services.app.volumes[0].tmpfs.bogus",
    ),
];

#[test]
fn unknown_and_host_path_keys_are_refused_at_every_level() {
    for (text, path) in REFUSED {
        assert!(rejection(text).contains(&format!("`{path}`")), "{path}");
    }
}

#[test]
fn every_unsupported_key_is_reported_at_once() {
    let text = "services:\n  app:\n    label_file: a\n    develop: {}\n";
    let message = rejection(text);
    assert!(message.contains("`services.app.label_file`"));
    assert!(message.contains("`services.app.develop`"));
}

#[test]
fn extension_keys_are_allowed_at_every_level() {
    let text = "x-top: 1\nservices:\n  app:\n    image: x\n    x-note: 1\n    build: {context: ., x-opt: 1}\n    volumes: [{type: volume, source: v, target: /v, x-m: 1}]\nvolumes:\n  v:\n    x-vol: 1\n";
    assert!(compose::parse(text).is_ok());
}

#[test]
fn plain_anchors_and_one_merge_level_are_still_accepted() {
    let text = "x-base: &base\n  restart: always\nservices:\n  app:\n    <<: *base\n    image: a\n";
    assert!(compose::parse(text).is_ok());
}

#[test]
fn interpolated_driver_options_are_refused() {
    for opts in [
        "{type: '$TYPE', o: bind, device: ./x}",
        "{type: none, o: 'bi$ND', device: ./x}",
        "{type: none, o: bind, device: '$DEVICE'}",
    ] {
        let text = format!("volumes:\n  v:\n    driver_opts: {opts}\n");
        assert!(rejection(&text).contains("interpolates"), "{opts}");
    }
}

#[test]
fn the_last_of_ro_and_rw_decides_the_access() {
    let read_write = first_mount("./data:/data:ro,rw").unwrap();
    assert!(matches!(
        read_write,
        Mount::Relative {
            access: Access::ReadWrite,
            ..
        }
    ));
    let read_only = first_mount("./data:/data:rw,ro").unwrap();
    assert!(matches!(
        read_only,
        Mount::Relative {
            access: Access::ReadOnly,
            ..
        }
    ));
}

#[test]
fn an_oci_layout_build_context_is_refused() {
    let text = "services:\n  app:\n    build:\n      context: .\n      additional_contexts:\n        base: oci-layout:///etc\n";
    assert!(rejection(text).contains("oci-layout"));
}

#[test]
fn volumes_from_is_refused() {
    let text = "services:\n  app:\n    volumes_from: ['container:x']\n";
    assert!(rejection(text).contains("services.app."));
}

#[test]
fn only_the_tun_device_is_accepted_as_a_device() {
    let tun = "services:\n  app:\n    devices:\n      - /dev/net/tun:/dev/net/tun\n";
    assert!(compose::parse(tun).is_ok());
    for device in [
        "/dev/sda:/dev/sda",
        "/dev/net/tun",
        "/dev/net/tun:/dev/net/tun:rwm",
    ] {
        let text = format!("services:\n  app:\n    devices: ['{device}']\n");
        assert!(
            rejection(&text).contains("`services.app.devices[0]`"),
            "{device}"
        );
    }
    let long = "services:\n  app:\n    devices:\n      - {source: /dev/sda, target: /dev/sda}\n";
    assert!(rejection(long).contains("`services.app.devices[0]`"));
}

#[test]
fn a_chained_merge_names_the_left_over_key() {
    let text = "x-b: &b\n  volumes: ['./data:/data']\nx-a: &a\n  <<: *b\n  image: alpine\nservices:\n  app:\n    <<: *a\n";
    assert!(rejection(text).contains("`services.app.<<`"));
}

#[test]
fn valid_nested_compose_keys_are_accepted() {
    let text = "services:
  app:
    image: x
    secrets: [{source: s, target: t, uid: '1', gid: '1', mode: 288}]
    configs: [{source: c, target: /c}]
    networks:
      n: {aliases: [a], ipv4_address: 10.0.0.2, priority: 1}
    volumes:
      - {type: bind, source: ./a, target: /a, read_only: true, bind: {create_host_path: false}}
      - {type: volume, source: v, target: /v, volume: {nocopy: true}}
      - {type: tmpfs, target: /t, tmpfs: {size: 100}}
networks:
  n: {driver: bridge, internal: true, ipam: {config: [{subnet: 10.0.0.0/24}]}}
volumes:
  v: {driver: local, labels: {a: b}}
secrets:
  s: {file: ./s.env}
configs:
  c: {content: hi}
";
    assert!(compose::parse(text).is_ok());
}

#[test]
fn driver_options_without_a_dollar_are_accepted() {
    let text =
        "volumes:\n  v:\n    driver_opts: {type: nfs, o: 'addr=10.0.0.1,rw', device: ':/export'}\n";
    assert!(compose::parse(text).is_ok());
}

#[test]
fn a_git_at_context_without_a_host_and_path_is_a_checkout_path() {
    let found = extra_contexts("\n        a: git@x/../../..\n");
    assert_eq!(found.unwrap(), ["git@x/../../.."]);
    let late = extra_contexts("\n        a: 'git@x/../../../:/../etc'\n");
    assert_eq!(late.unwrap(), ["git@x/../../../:/../etc"]);
}

#[test]
fn additional_contexts_with_other_schemes_are_refused() {
    for value in [
        "oci-layout:///etc",
        "https_x://y",
        "foo://bar",
        "HTTPS://x/y",
    ] {
        let text = format!(
            "services:\n  app:\n    build:\n      context: .\n      additional_contexts:\n        a: {value}\n"
        );
        assert!(
            rejection(&text).contains("scheme Aegis does not support"),
            "{value}"
        );
    }
}

fn first_mount_with(mount: &str, values: &HostValues) -> Result<Mount, ParseError> {
    let text = format!("services:\n  app:\n    volumes:\n      - {mount}\n");
    let summary = compose::parse_with(&text, values)?;
    let service = summary.services().iter().next();
    let found = service.and_then(|service| service.mounts().iter().next().cloned());
    found.ok_or_else(|| ParseError::Invalid("no mount".to_owned()))
}

#[test]
fn a_mount_from_the_host_home_resolves_to_a_host_path() {
    let values = HostValues::stand_ins()
        .with("AEGIS_HOST_HOME", "/home/jao")
        .unwrap();
    let mount = first_mount_with("${AEGIS_HOST_HOME}/.local/share/docker:/data:ro", &values);
    let Ok(Mount::HostPath { source, access, .. }) = mount else {
        panic!("not a host path: {mount:?}");
    };
    assert_eq!(source.as_str(), "/home/jao/.local/share/docker");
    assert_eq!(access, Access::ReadOnly);
}

#[test]
fn a_long_bind_mount_of_the_docker_socket_resolves_to_a_host_path() {
    let text = "services:\n  a:\n    volumes:\n      - type: bind\n        source: ${AEGIS_HOST_DOCKER_SOCKET}\n        target: /var/run/docker.sock\n";
    let summary = compose::parse(text).unwrap();
    let mounts = summary.services().as_slice()[0]
        .mounts()
        .as_slice()
        .to_vec();
    assert!(
        matches!(&mounts[0], Mount::HostPath { source, .. } if source.as_str() == "/run/user/1000/docker.sock")
    );
}

#[test]
fn a_host_variable_the_host_does_not_provide_rejects_the_mount() {
    let mount = first_mount_with("${AEGIS_HOST_HOME}/x:/data", &HostValues::none());
    assert!(
        matches!(mount, Err(ParseError::Invalid(reason)) if reason.contains("AEGIS_HOST_HOME"))
    );
}

#[test]
fn a_variable_that_is_not_a_host_variable_still_rejects_the_mount() {
    assert!(first_mount("${DATA}/x:/data").is_err());
}
