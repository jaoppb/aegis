//! The `firewall` key of a node, parsed from `aegis.toml`.

use aegis_adapters::policy;
use aegis_domain::{FirewallMode, TailnetNode};

#[cfg(test)]
fn node_of(text: &str) -> TailnetNode {
    policy::parse(text).unwrap().nodes().as_slice()[0].clone()
}

#[test]
fn a_node_leaves_the_firewall_to_tailscale_unless_it_picks_one() {
    let mode = |text| node_of(text).firewall();
    assert_eq!(mode("[nodes.a]\nexit_node = true\n"), FirewallMode::Auto);
    assert_eq!(
        mode("[nodes.a]\nexit_node = true\nfirewall = \"auto\"\n"),
        FirewallMode::Auto
    );
    assert_eq!(
        mode("[nodes.a]\nexit_node = true\nfirewall = \"nftables\"\n"),
        FirewallMode::Nftables
    );
    assert_eq!(
        mode("[nodes.a]\nexit_node = true\nfirewall = \"iptables\"\n"),
        FirewallMode::Iptables
    );
    assert!(policy::parse("[nodes.a]\nexit_node = true\nfirewall = \"pf\"\n").is_err());
}
