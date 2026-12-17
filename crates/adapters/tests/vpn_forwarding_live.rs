//! A tailnet client's traffic through a kernel-mode `via` exit node, against a real kernel. It is
//! ignored: it starts a privileged container, so it runs only when asked for, never in CI.
//!
//! ```text
//! cargo test -p aegis-gitops-adapters --test vpn_forwarding_live -- --ignored --nocapture
//! ```
//!
//! Needs Docker on a Linux host whose kernel has nftables and network namespaces; the `alpine`
//! image (override with `AEGIS_NET_IMAGE`) installs `iproute2` and `nftables` when it starts. The
//! namespace is shaped like the one of a `via` exit node behind gluetun (see
//! `fixtures/vpn_return_route.sh`). Forwarding and masquerade work there, but the replies of the
//! VPN match the VPN's default route before tailscale's table, so they never reach the client
//! unless the VPN side routes the tailnet's addresses to tailscale's table (#317).

use std::io::Write;
use std::process::{Command, Stdio};

const SCRIPT: &str = include_str!("fixtures/vpn_return_route.sh");

fn outcome(return_rule: bool) -> String {
    let image = std::env::var("AEGIS_NET_IMAGE").unwrap_or_else(|_| "alpine".into());
    let rule = format!("RETURN_RULE={}", u8::from(return_rule));
    let mut child = Command::new("docker")
        .args(["run", "--rm", "-i", "--privileged", "-e", &rule, &image, "sh"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(SCRIPT.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
#[ignore = "needs Docker and a kernel with nftables and network namespaces"]
fn a_client_reaches_the_vpn_only_when_replies_to_the_tailnet_use_tailscales_table() {
    assert_eq!(outcome(false), "unreachable");
    assert_eq!(outcome(true), "reachable");
}
