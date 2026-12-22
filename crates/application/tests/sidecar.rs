//! The sidecar override and Caddyfile rendered for each tailnet node of a stack.

use aegis_application::{
    Exposure, KeyUse, SidecarImages, SidecarSpec, TAILSCALE_IMAGE, is_sidecar_service,
    is_sidecar_volume, key_variable_of, sidecar_privileges, state_volume_of,
};
use aegis_domain::{
    CertExport, CertOwner, Cidr, Cidrs, ExitNode, FirewallMode, ImagePins, ImageRef, NodeLabel,
    PathHandling, Port, Route, RoutePath, Routes, ServiceName, ServiceNames, StackPolicy,
    StackState, TailnetName, TailnetNode, TailnetNodes, TailnetTag, TailnetTags, TunnelMode,
};

#[cfg(test)]
fn label(text: &str) -> NodeLabel {
    NodeLabel::new(text).unwrap()
}

#[cfg(test)]
fn service(text: &str) -> ServiceName {
    ServiceName::new(text).unwrap()
}

#[cfg(test)]
fn route(path: &str, target: &str, port: u16) -> Route {
    let path = RoutePath::new(path).unwrap();
    Route::new(path, service(target), Port::new(port).unwrap())
}

#[cfg(test)]
fn tags() -> TailnetTags {
    std::iter::once(TailnetTag::new("tag:app").unwrap()).collect()
}

#[cfg(test)]
fn tailnet() -> TailnetName {
    TailnetName::new("taildfab0.ts.net").unwrap()
}

/// A node that serves `app` over HTTPS at `/`, named after it.
#[cfg(test)]
fn web(name: &str) -> TailnetNode {
    let routes = Routes::new(vec![route("/", name, 80)]);
    TailnetNode::new(label(name)).with_routes(routes)
}

/// A node that `services` join, with no HTTPS.
#[cfg(test)]
fn raw(name: &str, services: &[&str]) -> TailnetNode {
    let joined = services.iter().map(|text| service(text)).collect();
    TailnetNode::new(label(name)).with_join(joined)
}

#[cfg(test)]
fn spec(node: &TailnetNode) -> SidecarSpec {
    SidecarSpec::new(node, tailnet())
}

#[cfg(test)]
fn monitoring() -> TailnetNode {
    let grafana = route("/grafana", "grafana", 3000);
    let prometheus = route("/prometheus", "prometheus", 9090).with_handling(PathHandling::Strip);
    TailnetNode::new(label("monitoring")).with_routes(Routes::new(vec![grafana, prometheus]))
}

#[test]
fn the_caddyfile_of_a_root_route_proxies_everything_to_the_service() {
    let caddyfile = spec(&web("vaultwarden")).caddyfile().unwrap();
    assert_eq!(
        caddyfile.as_str(),
        "vaultwarden.taildfab0.ts.net {\n  handle {\n    reverse_proxy vaultwarden:80\n  }\n}\n"
    );
}

#[test]
fn the_caddyfile_sends_each_path_prefix_to_its_service_and_strips_only_when_asked() {
    let caddyfile = spec(&monitoring()).caddyfile().unwrap();
    let expected = "monitoring.taildfab0.ts.net {
  @route0 path /prometheus /prometheus/*
  handle @route0 {
    uri strip_prefix /prometheus
    reverse_proxy prometheus:9090
  }
  @route1 path /grafana /grafana/*
  handle @route1 {
    reverse_proxy grafana:3000
  }
  handle {
    respond 404
  }
}
";
    assert_eq!(caddyfile.as_str(), expected);
}

#[test]
fn the_longest_prefix_comes_first_and_the_root_route_is_the_fallback() {
    let routes = vec![
        route("/", "ui", 80),
        route("/api", "api", 8080),
        route("/api/v2", "next", 9000),
    ];
    let node = TailnetNode::new(label("app")).with_routes(Routes::new(routes));
    let text = spec(&node).caddyfile().unwrap();
    let text = text.as_str();
    let position = |needle: &str| text.find(needle).unwrap();
    let order = [
        position("/api/v2 /api/v2/*"),
        position("path /api /api/*"),
        position("reverse_proxy ui:80"),
    ];
    assert!(order.is_sorted(), "{text}");
    assert!(!text.contains("respond 404"), "{text}");
}

#[test]
fn the_override_names_the_node_by_its_hostname_and_keeps_its_state_in_a_volume() {
    let text = spec(&web("vaultwarden")).render(KeyUse::Fresh);
    let yaml = text.compose().as_str();
    assert!(yaml.contains("  tailscale-vaultwarden:\n"), "{yaml}");
    assert!(yaml.contains("TS_HOSTNAME: vaultwarden\n"), "{yaml}");
    assert!(yaml.contains("- tailscale-state-vaultwarden:/var/lib/tailscale\n"));
}

#[test]
fn the_caddy_of_a_node_shares_its_sidecar_namespace_socket_and_caddyfile() {
    let text = spec(&web("vaultwarden")).render(KeyUse::Fresh);
    let yaml = text.compose().as_str();
    assert!(yaml.contains("  caddy-vaultwarden:\n"), "{yaml}");
    assert!(yaml.contains("network_mode: service:tailscale-vaultwarden\n"));
    assert!(yaml.contains("- tailscale-socket-vaultwarden:/var/run/tailscale:ro\n"));
    assert!(
        yaml.contains("source: aegis-caddyfile-vaultwarden\n"),
        "{yaml}"
    );
    assert!(yaml.contains("vaultwarden.taildfab0.ts.net {"));
}

#[test]
fn a_fresh_node_reads_its_own_key_variable_and_a_known_node_gets_none() {
    let node = web("vaultwarden");
    let fresh = spec(&node).render(KeyUse::Fresh);
    let reused = spec(&node).render(KeyUse::Reused);
    let line = "TS_AUTHKEY: \"${AEGIS_TS_AUTHKEY_VAULTWARDEN}\"";
    assert!(fresh.compose().as_str().contains(line));
    assert!(!reused.compose().as_str().contains("TS_AUTHKEY"));
}

#[test]
fn the_key_variable_of_a_hostname_with_dashes_is_a_valid_variable_name() {
    assert_eq!(
        key_variable_of(&label("time-machine")),
        "AEGIS_TS_AUTHKEY_TIME_MACHINE"
    );
}

#[test]
fn the_override_is_plain_yaml_without_tags_or_anchors() {
    let rendered = spec(&monitoring()).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    assert!(!yaml.contains('!') && !yaml.contains('&'), "{yaml}");
}

#[test]
fn rendering_twice_gives_the_same_text() {
    let node = monitoring();
    assert_eq!(
        spec(&node).render(KeyUse::Reused),
        spec(&node).render(KeyUse::Reused)
    );
}

#[test]
fn the_state_volume_of_a_node_is_named_after_its_hostname() {
    assert_eq!(
        state_volume_of(&label("sharefile")).unwrap().as_str(),
        "tailscale-state-sharefile"
    );
}

#[test]
fn a_node_with_only_services_runs_no_caddy_and_has_no_caddyfile() {
    let node = raw("sharefile", &["nfs", "timemachine"]);
    let rendered = spec(&node).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    assert_eq!(rendered.caddyfile(), None);
    assert!(!yaml.contains("caddy"), "{yaml}");
    assert!(!yaml.contains("tailscale-socket"), "{yaml}");
    assert!(!yaml.contains("configs"), "{yaml}");
}

#[test]
fn a_node_named_like_its_routed_service_does_not_take_the_service_name_as_hostname() {
    let yaml = spec(&web("vaultwarden")).render(KeyUse::Reused);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains("TS_HOSTNAME: vaultwarden\n"), "{yaml}");
    assert!(
        yaml.contains("    hostname: tailscale-vaultwarden\n"),
        "{yaml}"
    );
    assert!(!yaml.contains("    hostname: vaultwarden\n"), "{yaml}");
}

#[test]
fn a_raw_node_keeps_its_hostname_and_its_state_in_a_volume() {
    let yaml = spec(&raw("sharefile", &["nfs"])).render(KeyUse::Reused);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains("TS_HOSTNAME: sharefile\n"), "{yaml}");
    assert!(yaml.contains("hostname: tailscale-sharefile\n"), "{yaml}");
    assert!(yaml.contains("- tailscale-state-sharefile:/var/lib/tailscale\n"));
    assert!(yaml.contains("/dev/net/tun:/dev/net/tun"));
    assert!(!yaml.contains("TS_AUTHKEY"));
}

#[test]
fn every_service_of_a_node_joins_the_network_namespace_of_its_sidecar() {
    let node = raw("sharefile", &["nfs", "timemachine"]);
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    let joins = |name: &&str| {
        let joined = format!(
            "  {name}:\n    network_mode: service:tailscale-sharefile\n    depends_on:\n      tailscale-sharefile:\n        condition: service_started\n        restart: true\n"
        );
        yaml.contains(&joined)
    };
    assert!(["nfs", "timemachine"].iter().all(joins), "{yaml}");
    assert!(yaml.contains("TS_AUTHKEY: \"${AEGIS_TS_AUTHKEY_SHAREFILE}\""));
}

#[test]
fn the_override_of_a_node_with_only_services_has_only_the_state_volume() {
    let yaml = spec(&raw("sharefile", &["nfs"])).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(
        yaml.ends_with("volumes:\n  tailscale-state-sharefile:\n"),
        "{yaml}"
    );
}

#[test]
fn a_node_may_serve_routes_and_have_services_join_it() {
    let routes = Routes::new(vec![route("/", "admin", 80)]);
    let services = ServiceNames::new(vec![service("nfs")]);
    let node = TailnetNode::new(label("both"))
        .with_routes(routes)
        .with_join(services);
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains("  caddy-both:\n"), "{yaml}");
    assert!(yaml.contains("  nfs:\n    network_mode: service:tailscale-both\n"));
}

#[test]
fn two_nodes_of_a_stack_render_without_sharing_a_name() {
    let first = spec(&web("alpha")).render(KeyUse::Fresh);
    let second = spec(&raw("beta", &["nfs"])).render(KeyUse::Fresh);
    let second = second.compose().as_str();
    let names = ["tailscale-alpha", "caddy-alpha", "tailscale-state-alpha"];
    assert!(names.iter().all(|name| !second.contains(name)));
    assert!(first.compose().as_str().contains("tailscale-alpha"));
}

#[test]
fn the_names_aegis_injects_for_a_node_are_reserved_only_for_declared_nodes() {
    let nodes = TailnetNodes::new(vec![web("alpha"), raw("beta", &["nfs"])]);
    assert!(is_sidecar_service("tailscale-alpha", &nodes));
    assert!(is_sidecar_service("caddy-beta", &nodes));
    assert!(is_sidecar_volume("tailscale-state-beta", &nodes));
    assert!(is_sidecar_volume("tailscale-socket-alpha", &nodes));
    assert!(!is_sidecar_service("tailscale-gamma", &nodes));
    assert!(!is_sidecar_service("tailscale", &nodes));
    assert!(!is_sidecar_volume("tailscale-state", &nodes));
}

#[test]
fn the_exposure_of_a_policy_lists_every_node_with_the_stack_tags() {
    let nodes = TailnetNodes::new(vec![web("alpha"), raw("beta", &["nfs"])]);
    let policy = StackPolicy::new(nodes, tags(), StackState::Active);
    let exposure = Exposure::for_policy(&policy).unwrap();
    let each = exposure.each();
    assert_eq!(each.len(), 2);
    assert_eq!(each[0].node().hostname().as_str(), "alpha");
    assert_eq!(each[1].node().hostname().as_str(), "beta");
    assert!(each.iter().all(|asked| asked.tags() == &tags()));
}

#[test]
fn a_node_with_its_own_tags_carries_them_instead_of_the_stack_tags() {
    let admin: TailnetTags = std::iter::once(TailnetTag::new("tag:admin").unwrap()).collect();
    let nodes = TailnetNodes::new(vec![web("alpha").with_tags(admin.clone()), web("beta")]);
    let policy = StackPolicy::new(nodes, tags(), StackState::Active);
    let each = Exposure::for_policy(&policy).unwrap().each();
    assert_eq!(each[0].tags(), &admin);
    assert_eq!(each[1].tags(), &tags());
}

#[test]
fn a_policy_without_nodes_has_no_exposure() {
    assert_eq!(Exposure::for_policy(&StackPolicy::default()), None);
}

#[test]
fn stripping_the_prefix_of_the_root_route_changes_nothing() {
    let root = route("/", "ui", 80).with_handling(PathHandling::Strip);
    let node = TailnetNode::new(label("app")).with_routes(Routes::new(vec![root]));
    let kept = TailnetNode::new(label("app")).with_routes(Routes::new(vec![route("/", "ui", 80)]));
    assert_eq!(spec(&node).caddyfile(), spec(&kept).caddyfile());
}

#[test]
fn routes_with_paths_of_the_same_length_keep_the_order_they_were_listed_in() {
    let routes = vec![route("/bb", "second", 2), route("/aa", "first", 1)];
    let node = TailnetNode::new(label("app")).with_routes(Routes::new(routes));
    let text = spec(&node).caddyfile().unwrap();
    let text = text.as_str();
    let second = text.find("second:2").unwrap();
    let first = text.find("first:1").unwrap();
    assert!(second < first, "{text}");
}

#[test]
fn the_sidecar_of_a_node_with_joined_services_runs_kernel_networking() {
    let yaml = spec(&raw("sharefile", &["nfs"])).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains("      TS_USERSPACE: \"false\"\n"), "{yaml}");
}

#[test]
fn the_sidecar_of_a_node_with_only_routes_runs_kernel_networking() {
    let yaml = spec(&web("vaultwarden")).render(KeyUse::Reused);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains("      TS_USERSPACE: \"false\"\n"), "{yaml}");
}

#[test]
fn caddy_follows_a_restart_of_its_sidecar() {
    let yaml = spec(&web("vaultwarden")).render(KeyUse::Reused);
    let yaml = yaml.compose().as_str();
    let follows = "    depends_on:\n      tailscale-vaultwarden:\n        condition: service_started\n        restart: true\n";
    assert!(yaml.contains(follows), "{yaml}");
}

#[test]
fn only_the_sidecar_is_given_the_tun_device_and_net_admin() {
    let yaml = spec(&web("app")).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    let privileges = sidecar_privileges();
    assert_eq!(yaml.matches(&privileges).count(), 1, "{yaml}");
    assert_eq!(yaml.matches("devices:").count(), 1, "{yaml}");
    assert_eq!(yaml.matches("cap_add:").count(), 1, "{yaml}");
    assert!(yaml.contains("      - NET_ADMIN\n"), "{yaml}");
}

#[test]
fn the_privileges_of_a_sidecar_are_the_tun_device_and_net_admin_and_nothing_else() {
    assert_eq!(
        sidecar_privileges(),
        "    devices:\n      - /dev/net/tun:/dev/net/tun\n    cap_add:\n      - NET_ADMIN"
    );
}

#[cfg(test)]
fn pinned(tailscale: &str, caddy: &str) -> SidecarImages {
    let image = |text: &str| ImageRef::new(text).unwrap();
    let pins = ImagePins::none().with_tailscale(image(tailscale));
    SidecarImages::from_pins(pins.with_caddy(image(caddy)))
}

#[test]
fn with_nothing_pinned_the_override_runs_the_images_aegis_ships_with() {
    let text = spec(&web("app")).render(KeyUse::Fresh);
    let yaml = text.compose().as_str();
    assert!(
        yaml.contains(&format!("image: {TAILSCALE_IMAGE}")),
        "{yaml}"
    );
    assert!(yaml.contains("image: caddy:2.11.9"), "{yaml}");
}

#[test]
fn pinned_images_replace_the_built_in_ones_in_the_override() {
    let images = pinned("tailscale/tailscale:v9.9.9", "caddy:9.9.9");
    let text = spec(&web("app")).with_images(images).render(KeyUse::Fresh);
    let yaml = text.compose().as_str();
    assert!(yaml.contains("image: tailscale/tailscale:v9.9.9"), "{yaml}");
    assert!(yaml.contains("image: caddy:9.9.9"), "{yaml}");
    assert!(!yaml.contains(TAILSCALE_IMAGE), "{yaml}");
}

#[test]
fn pinning_one_image_leaves_the_other_at_its_built_in_value() {
    let caddy = ImageRef::new("caddy:9.9.9").unwrap();
    let images = SidecarImages::from_pins(ImagePins::none().with_caddy(caddy));
    let text = spec(&web("app")).with_images(images).render(KeyUse::Fresh);
    let yaml = text.compose().as_str();
    assert!(
        yaml.contains(&format!("image: {TAILSCALE_IMAGE}")),
        "{yaml}"
    );
    assert!(yaml.contains("image: caddy:9.9.9"), "{yaml}");
}

#[test]
fn the_exposure_of_a_policy_carries_the_images_it_pins() {
    let caddy = ImageRef::new("caddy:9.9.9").unwrap();
    let pins = ImagePins::none().with_caddy(caddy);
    let nodes = TailnetNodes::new(vec![web("app")]);
    let policy = StackPolicy::new(nodes, tags(), StackState::Active).with_images(pins);
    let exposure = Exposure::for_policy(&policy).unwrap();
    let asked = exposure.each();
    assert_eq!(asked[0].images().caddy(), "caddy:9.9.9");
    assert_eq!(asked[0].images().tailscale(), TAILSCALE_IMAGE);
}

#[test]
fn an_exit_node_advertises_itself_and_forwards_packets() {
    let node = raw("proxy", &["vpn"]).with_exit_node(ExitNode::Offered);
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(
        yaml.contains("      TS_EXTRA_ARGS: \"--advertise-exit-node\"\n"),
        "{yaml}"
    );
    assert!(!yaml.contains("TS_ROUTES"), "{yaml}");
    assert!(
        yaml.contains(
            "    sysctls:\n      - net.ipv4.ip_forward=1\n      - net.ipv6.conf.all.forwarding=1\n"
        ),
        "{yaml}"
    );
}

#[test]
fn subnet_routes_are_advertised_as_a_comma_list_and_forward_packets() {
    let networks = Cidrs::new(vec![
        Cidr::new("192.168.1.0/24").unwrap(),
        Cidr::new("fd00::/8").unwrap(),
    ]);
    let node = web("lan").with_advertised_routes(networks);
    let yaml = spec(&node).render(KeyUse::Reused);
    let yaml = yaml.compose().as_str();
    assert!(
        yaml.contains("      TS_ROUTES: \"192.168.1.0/24,fd00::/8\"\n"),
        "{yaml}"
    );
    assert!(!yaml.contains("TS_EXTRA_ARGS"), "{yaml}");
    assert!(yaml.contains("    sysctls:\n"), "{yaml}");
}

#[test]
fn a_node_that_advertises_nothing_gets_no_advertising_and_no_sysctls() {
    let yaml = spec(&web("plain")).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    for absent in ["TS_EXTRA_ARGS", "TS_ROUTES", "sysctls"] {
        assert!(!yaml.contains(absent), "{absent} in {yaml}");
    }
}

#[test]
fn a_node_via_a_vpn_service_joins_its_namespace_instead_of_having_a_hostname() {
    let node = raw("proxy", &[])
        .with_via(ServiceName::new("gluetun").unwrap())
        .with_exit_node(ExitNode::Offered);
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(
        yaml.contains(
            "    network_mode: service:gluetun\n    depends_on:\n      gluetun:\n        condition: service_started\n        restart: true\n"
        ),
        "{yaml}"
    );
    assert!(!yaml.contains("hostname: tailscale-proxy"), "{yaml}");
    assert!(yaml.contains("      TS_HOSTNAME: proxy\n"), "{yaml}");
    assert!(yaml.contains("      - /dev/net/tun:/dev/net/tun"), "{yaml}");
}

#[test]
fn a_node_without_via_keeps_its_own_hostname() {
    let yaml = spec(&raw("app", &[])).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains("    hostname: tailscale-app\n"), "{yaml}");
    assert!(!yaml.contains("network_mode: service:"), "{yaml}");
}

#[cfg(test)]
fn userspace(node: TailnetNode) -> TailnetNode {
    node.with_tunnel_mode(TunnelMode::Userspace)
}

#[test]
fn a_node_runs_kernel_networking_unless_it_opts_into_userspace() {
    let yaml = spec(&web("app")).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains("TS_USERSPACE: \"false\""), "{yaml}");
    assert!(yaml.contains(&sidecar_privileges()), "{yaml}");
}

#[test]
fn a_userspace_sidecar_has_no_tun_device_no_capability_and_no_sysctls() {
    let node = userspace(web("app").with_exit_node(ExitNode::Offered));
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains("TS_USERSPACE: \"true\""), "{yaml}");
    for absent in [
        "devices:",
        "cap_add:",
        "NET_ADMIN",
        "/dev/net/tun",
        "sysctls:",
    ] {
        assert!(!yaml.contains(absent), "{absent} in {yaml}");
    }
    assert!(yaml.contains("--advertise-exit-node"), "{yaml}");
}

#[test]
fn a_userspace_node_with_one_root_route_is_served_straight_to_its_service() {
    let rendered = spec(&userspace(web("vault"))).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    assert_eq!(rendered.caddyfile(), None);
    assert!(!yaml.contains("caddy-vault"), "{yaml}");
    assert!(
        yaml.contains("TS_SERVE_CONFIG: /config/serve.json"),
        "{yaml}"
    );
    assert!(yaml.contains("\"${TS_CERT_DOMAIN}:443\""), "{yaml}");
    assert!(yaml.contains("\"Proxy\": \"http://vault:80\""), "{yaml}");
    assert!(yaml.contains("source: aegis-serve-vault\n"), "{yaml}");
}

#[test]
fn a_userspace_node_with_several_routes_puts_caddy_on_the_loopback_behind_serve() {
    let rendered = spec(&userspace(monitoring())).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    let caddyfile = rendered.caddyfile().unwrap().as_str().to_owned();
    assert!(caddyfile.contains("auto_https off"), "{caddyfile}");
    assert!(caddyfile.contains("http://127.0.0.1:8080 {"), "{caddyfile}");
    assert!(caddyfile.contains("bind 127.0.0.1"), "{caddyfile}");
    assert!(
        yaml.contains("\"Proxy\": \"http://127.0.0.1:8080\""),
        "{yaml}"
    );
    assert!(yaml.contains("caddy-monitoring:"), "{yaml}");
    assert!(!yaml.contains("tailscale-socket"), "{yaml}");
    assert!(!yaml.contains("TS_SOCKET"), "{yaml}");
}

#[test]
fn a_userspace_route_with_a_stripped_prefix_goes_through_caddy() {
    let stripped = route("/", "app", 80).with_handling(PathHandling::Strip);
    let node = userspace(TailnetNode::new(label("app")).with_routes(Routes::new(vec![stripped])));
    let rendered = spec(&node).render(KeyUse::Fresh);
    assert!(rendered.caddyfile().is_some());
}

#[test]
fn a_userspace_node_that_serves_no_route_has_no_serve_configuration() {
    let node = userspace(TailnetNode::new(label("exit")).with_exit_node(ExitNode::Offered));
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(!yaml.contains("TS_SERVE_CONFIG"), "{yaml}");
    assert!(!yaml.contains("configs:"), "{yaml}");
}

#[test]
fn a_userspace_node_behind_a_vpn_service_joins_its_namespace_with_no_privilege() {
    let node = userspace(TailnetNode::new(label("exit")).with_via(service("gluetun")));
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains("network_mode: service:gluetun"), "{yaml}");
    assert!(!yaml.contains("NET_ADMIN"), "{yaml}");
}

#[cfg(test)]
fn exporting(node: TailnetNode, readers: &[&str]) -> TailnetNode {
    let services = readers.iter().map(|text| service(text)).collect();
    node.with_certs(CertExport::to_services(services))
}

#[test]
fn a_node_that_exports_certs_gets_a_renewing_service_and_a_volume() {
    let node = exporting(raw("clip", &["clip-cascade"]), &["clip-cascade"]);
    let rendered = spec(&node).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    assert!(yaml.contains("  certs-clip:\n"), "{yaml}");
    assert!(yaml.contains("cert --cert-file=/certs/fullchain.pem --key-file=/certs/privkey.pem clip.taildfab0.ts.net"), "{yaml}");
    assert!(yaml.contains("sleep 43200"), "{yaml}");
    assert!(yaml.contains("chmod 0600 /certs/privkey.pem"), "{yaml}");
    assert!(!yaml.contains("chown"), "{yaml}");
    assert!(yaml.contains("  tailscale-certs-clip:\n"), "{yaml}");
    assert!(
        yaml.contains("TS_SOCKET: /var/run/tailscale/tailscaled.sock"),
        "{yaml}"
    );
}

#[test]
fn a_joined_reader_mounts_the_certs_read_only_and_waits_for_them() {
    let node = exporting(raw("clip", &["clip-cascade"]), &["clip-cascade"]);
    let rendered = spec(&node).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    let expected = "  clip-cascade:
    network_mode: service:tailscale-clip
    depends_on:
      tailscale-clip:
        condition: service_started
        restart: true
      certs-clip:
        condition: service_healthy
    volumes:
      - tailscale-certs-clip:/certs:ro
";
    assert!(yaml.contains(expected), "{yaml}");
}

#[test]
fn a_reader_outside_the_node_gets_only_the_mount_and_the_dependency() {
    let node = exporting(web("app"), &["worker"]);
    let rendered = spec(&node).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    let expected = "  worker:
    volumes:
      - tailscale-certs-app:/certs:ro
    depends_on:
      certs-app:
        condition: service_healthy
";
    assert!(yaml.contains(expected), "{yaml}");
}

#[test]
fn a_cert_owner_owns_both_files() {
    let owner = CertOwner::new("1000:1001").unwrap();
    let export = CertExport::to_services(std::iter::once(service("clip-cascade")).collect());
    let node = raw("clip", &["clip-cascade"]).with_certs(export.owned_by(owner));
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(
        yaml.contains("chown 1000:1001 /certs/fullchain.pem /certs/privkey.pem"),
        "{yaml}"
    );
}

#[test]
fn a_userspace_node_exports_certs_through_a_shared_socket_with_no_privilege() {
    let node = exporting(userspace(web("app")), &["app"]);
    let rendered = spec(&node).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    assert!(yaml.contains("  certs-app:\n"), "{yaml}");
    assert!(
        yaml.contains("TS_SOCKET: /var/run/tailscale/tailscaled.sock"),
        "{yaml}"
    );
    assert!(!yaml.contains("NET_ADMIN"), "{yaml}");
}

#[test]
fn a_node_that_exports_nothing_renders_no_certs_service() {
    let rendered = spec(&web("app")).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    assert!(!yaml.contains("certs"), "{yaml}");
}

#[test]
fn the_certs_service_and_volume_are_reserved_names_of_a_node() {
    let nodes = TailnetNodes::new(vec![raw("alpha", &["x"])]);
    assert!(is_sidecar_service("certs-alpha", &nodes));
    assert!(is_sidecar_volume("tailscale-certs-alpha", &nodes));
}

#[test]
fn a_node_that_asks_for_nftables_renders_the_firewall_mode_of_tailscale() {
    let node = web("proxy")
        .with_exit_node(ExitNode::Offered)
        .with_firewall(FirewallMode::Nftables);
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(
        yaml.contains("      TS_DEBUG_FIREWALL_MODE: \"nftables\"\n"),
        "{yaml}"
    );
}

#[test]
fn a_node_that_asks_for_iptables_renders_the_firewall_mode_of_tailscale() {
    let node = web("proxy").with_firewall(FirewallMode::Iptables);
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(
        yaml.contains("      TS_DEBUG_FIREWALL_MODE: \"iptables\"\n"),
        "{yaml}"
    );
}

#[test]
fn a_node_left_on_auto_renders_no_firewall_mode() {
    let node = web("proxy").with_exit_node(ExitNode::Offered);
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(!yaml.contains("TS_DEBUG_FIREWALL_MODE"), "{yaml}");
}

#[test]
fn a_nftables_sidecar_keeps_the_tun_device_and_net_admin_only() {
    let node = web("proxy").with_firewall(FirewallMode::Nftables);
    let yaml = spec(&node).render(KeyUse::Fresh);
    let yaml = yaml.compose().as_str();
    assert!(yaml.contains(&sidecar_privileges()), "{yaml}");
    assert!(!yaml.contains("NET_RAW"), "{yaml}");
}

/// The keys of the `services` of an override, in order of name.
#[cfg(test)]
fn service_keys(yaml: &str) -> Vec<String> {
    let services = yaml.lines().skip(1);
    let services = services.take_while(|line| line.starts_with(' '));
    let keys = services.filter_map(|line| line.strip_prefix("  ")?.strip_suffix(':'));
    let mut names: Vec<String> = keys
        .filter(|key| !key.starts_with(' '))
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

#[test]
fn the_render_reports_every_service_it_adds_and_no_other() {
    let export = CertExport::to_services(std::iter::once(service("clip")).collect());
    let nodes = [
        web("alpha"),
        web("beta").with_tunnel_mode(TunnelMode::Userspace),
        raw("gamma", &["nfs"]),
        monitoring().with_certs(export),
    ];
    for node in &nodes {
        let rendered = spec(node).render(KeyUse::Fresh);
        let added = rendered.added().as_slice().iter();
        let mut reported: Vec<String> = added.map(|each| each.service().to_string()).collect();
        let joined = node.join().iter().chain(node.certs().services().iter());
        reported.extend(joined.map(ToString::to_string));
        reported.sort();
        assert_eq!(service_keys(rendered.compose().as_str()), reported);
    }
}
