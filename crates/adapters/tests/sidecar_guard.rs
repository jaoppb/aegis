//! The narrow allowlist of the generated sidecar override: what Aegis renders passes, and a
//! renderer that widened the privileges would not.

use aegis_adapters::sidecar_guard::check;
use aegis_application::{KeyUse, SidecarSpec};
use aegis_domain::{
    ExitNode, NodeLabel, Port, Route, RoutePath, Routes, ServiceName, TailnetName, TailnetNode,
    TunnelMode,
};

#[cfg(test)]
fn node() -> NodeLabel {
    NodeLabel::new("app").unwrap()
}

#[cfg(test)]
fn rendered(key: KeyUse) -> String {
    let route = Route::new(
        RoutePath::new("/").unwrap(),
        ServiceName::new("web").unwrap(),
        Port::new(80).unwrap(),
    );
    let tailnet = TailnetName::new("taildfab0.ts.net").unwrap();
    let node = TailnetNode::new(node()).with_routes(Routes::new(vec![route]));
    SidecarSpec::new(&node, tailnet)
        .render(key)
        .compose()
        .as_str()
        .to_owned()
}

#[cfg(test)]
fn rejects(widened: &str) -> String {
    check(widened, &node(), TunnelMode::Kernel)
        .unwrap_err()
        .to_string()
}

#[test]
fn the_override_aegis_renders_passes_with_a_key_and_without() {
    assert_eq!(
        check(&rendered(KeyUse::Fresh), &node(), TunnelMode::Kernel),
        Ok(())
    );
    assert_eq!(
        check(&rendered(KeyUse::Reused), &node(), TunnelMode::Kernel),
        Ok(())
    );
}

#[test]
fn a_second_capability_on_the_sidecar_is_rejected() {
    let yaml = rendered(KeyUse::Fresh).replace(
        "      - NET_ADMIN\n",
        "      - NET_ADMIN\n      - SYS_ADMIN\n",
    );
    assert!(rejects(&yaml).contains("`cap_add`"));
}

#[test]
fn another_device_on_the_sidecar_is_rejected() {
    let yaml = rendered(KeyUse::Fresh).replace(
        "      - /dev/net/tun:/dev/net/tun\n",
        "      - /dev/net/tun:/dev/net/tun\n      - /dev/mem:/dev/mem\n",
    );
    assert!(rejects(&yaml).contains("`devices`"));
}

#[test]
fn a_privileged_sidecar_is_rejected() {
    let yaml =
        rendered(KeyUse::Fresh).replace("    cap_add:\n", "    privileged: true\n    cap_add:\n");
    assert!(rejects(&yaml).contains("`privileged`"));
}

#[test]
fn the_tun_device_on_caddy_is_rejected() {
    let yaml = rendered(KeyUse::Fresh).replace(
        "    image: caddy:",
        "    devices:\n      - /dev/net/tun:/dev/net/tun\n    image: caddy:",
    );
    assert!(rejects(&yaml).contains("service `caddy-app`"));
}

#[test]
fn a_host_path_mounted_by_any_service_is_rejected() {
    let yaml = rendered(KeyUse::Fresh).replace(
        "      - tailscale-state-app:",
        "      - /var/run/docker.sock:/var/run/docker.sock\n      - tailscale-state-app:",
    );
    assert!(rejects(&yaml).contains("/var/run/docker.sock"));
}

#[test]
fn a_sidecar_without_its_pinned_privileges_is_rejected() {
    let yaml = rendered(KeyUse::Fresh).replace("    cap_add:\n      - NET_ADMIN\n", "");
    assert!(rejects(&yaml).contains("`cap_add`"));
}

#[test]
fn a_top_level_key_aegis_does_not_write_is_rejected() {
    let yaml = format!(
        "{}secrets:\n  leak:\n    file: /etc/shadow\n",
        rendered(KeyUse::Fresh)
    );
    assert!(rejects(&yaml).contains("`secrets`"));
}

#[test]
fn text_that_is_not_an_override_is_rejected() {
    assert!(rejects("- just\n- a list\n").contains("not a mapping"));
}

#[cfg(test)]
fn exit_node() -> String {
    let tailnet = TailnetName::new("taildfab0.ts.net").unwrap();
    let node = TailnetNode::new(node()).with_exit_node(ExitNode::Offered);
    SidecarSpec::new(&node, tailnet)
        .render(KeyUse::Fresh)
        .compose()
        .as_str()
        .to_owned()
}

#[test]
fn the_override_of_an_exit_node_passes_with_its_forwarding_sysctls() {
    assert_eq!(check(&exit_node(), &node(), TunnelMode::Kernel), Ok(()));
}

#[test]
fn another_sysctl_on_the_sidecar_is_rejected() {
    let yaml = exit_node().replace(
        "      - net.ipv4.ip_forward=1\n",
        "      - net.ipv4.ip_forward=1\n      - kernel.shmmax=1\n",
    );
    assert!(rejects(&yaml).contains("`sysctls`"));
}

#[test]
fn sysctls_on_a_service_other_than_the_sidecar_are_rejected() {
    let yaml = rendered(KeyUse::Fresh).replace(
        "  caddy-app:\n",
        "  caddy-app:\n    sysctls:\n      - net.ipv4.ip_forward=1\n",
    );
    assert!(rejects(&yaml).contains("`sysctls`"), "{yaml}");
}

#[test]
fn the_override_of_a_node_via_a_vpn_service_passes() {
    let tailnet = TailnetName::new("taildfab0.ts.net").unwrap();
    let vpn = aegis_domain::ServiceName::new("gluetun").unwrap();
    let vpn_node = TailnetNode::new(node()).with_via(vpn);
    let rendered = SidecarSpec::new(&vpn_node, tailnet).render(KeyUse::Fresh);
    assert_eq!(
        check(rendered.compose().as_str(), &node(), TunnelMode::Kernel),
        Ok(())
    );
}

#[cfg(test)]
fn userspace_override() -> String {
    let tailnet = TailnetName::new("taildfab0.ts.net").unwrap();
    let route = Route::new(
        RoutePath::new("/").unwrap(),
        ServiceName::new("web").unwrap(),
        Port::new(80).unwrap(),
    );
    let node = TailnetNode::new(node())
        .with_routes(Routes::new(vec![route]))
        .with_exit_node(ExitNode::Offered)
        .with_tunnel_mode(TunnelMode::Userspace);
    let rendered = SidecarSpec::new(&node, tailnet).render(KeyUse::Fresh);
    rendered.compose().as_str().to_owned()
}

#[test]
fn the_override_of_a_userspace_node_passes_with_no_privilege() {
    let yaml = userspace_override();
    assert_eq!(check(&yaml, &node(), TunnelMode::Userspace), Ok(()));
}

#[test]
fn a_userspace_sidecar_that_carries_the_tun_device_is_rejected() {
    let yaml = userspace_override().replace(
        "    restart: unless-stopped\n",
        "    restart: unless-stopped\n    devices:\n      - /dev/net/tun:/dev/net/tun\n",
    );
    let error = check(&yaml, &node(), TunnelMode::Userspace).unwrap_err();
    assert!(error.to_string().contains("`devices`"), "{error}");
}

#[test]
fn a_userspace_sidecar_that_adds_net_admin_is_rejected() {
    let yaml = userspace_override().replace(
        "    restart: unless-stopped\n",
        "    restart: unless-stopped\n    cap_add:\n      - NET_ADMIN\n",
    );
    assert!(check(&yaml, &node(), TunnelMode::Userspace).is_err());
}

#[test]
fn a_kernel_override_is_rejected_when_the_node_is_userspace() {
    let yaml = rendered(KeyUse::Fresh);
    assert!(check(&yaml, &node(), TunnelMode::Userspace).is_err());
}

#[test]
fn the_override_of_a_node_that_exports_certs_passes_with_no_privilege() {
    let tailnet = TailnetName::new("taildfab0.ts.net").unwrap();
    let export = aegis_domain::CertExport::to_services(
        std::iter::once(ServiceName::new("web").unwrap()).collect(),
    );
    let joined = std::iter::once(ServiceName::new("web").unwrap()).collect();
    let found = TailnetNode::new(node())
        .with_join(joined)
        .with_certs(export);
    let rendered = SidecarSpec::new(&found, tailnet).render(KeyUse::Fresh);
    let yaml = rendered.compose().as_str();
    assert_eq!(check(yaml, &node(), TunnelMode::Kernel), Ok(()));
}

#[test]
fn a_certs_service_that_widens_its_privileges_is_rejected() {
    let yaml = "services:\n  certs-n:\n    privileged: true\n";
    assert!(check(yaml, &node(), TunnelMode::Kernel).is_err());
}
