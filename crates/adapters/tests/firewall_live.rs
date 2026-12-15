//! The firewall mode Aegis renders for a sidecar, against a real kernel and a real tailnet. It is
//! ignored: it starts a privileged-capability container and joins a node to a tailnet, so it runs
//! only when asked for, never in CI.
//!
//! ```text
//! AEGIS_TS_AUTHKEY=<ephemeral, tagged, reusable key> \
//!     cargo test -p aegis-gitops-adapters --test firewall_live -- --ignored --nocapture
//! ```
//!
//! Needs Docker on a Linux host whose kernel has nftables and `/dev/net/tun`. The sidecar gets
//! exactly what Aegis grants (`NET_ADMIN` and the TUN device, no `NET_RAW`), kernel networking,
//! `TS_DEBUG_FIREWALL_MODE=nftables` and an exit node to advertise. The test passes when the node
//! reaches `Running` and `tailscaled` reports no firewall error, the `iptables ... Table does not
//! exist` health message of a host whose kernel lacks the iptables backend. `AEGIS_TS_IMAGE`
//! overrides the pinned image. The key goes to docker through the environment, never through an
//! argument, and nothing here prints it.

use std::process::Command;
use std::time::Duration;

#[cfg(test)]
const IMAGE: &str = "tailscale/tailscale:v1.104.7";
#[cfg(test)]
const POLLS: usize = 30;
#[cfg(test)]
const PAUSE: Duration = Duration::from_secs(2);
/// What the sidecar gets from Aegis: the TUN device, `NET_ADMIN` and the forwarding sysctls.
#[cfg(test)]
const GRANTS: [&str; 8] = [
    "--cap-add",
    "NET_ADMIN",
    "--device",
    "/dev/net/tun:/dev/net/tun",
    "--sysctl",
    "net.ipv4.ip_forward=1",
    "--sysctl",
    "net.ipv6.conf.all.forwarding=1",
];

/// The throwaway sidecar, removed with its volume on drop.
#[cfg(test)]
struct Sidecar(String);

#[cfg(test)]
fn docker_quiet(arguments: &[&str]) {
    drop(Command::new("docker").args(arguments).output());
}

#[cfg(test)]
impl Drop for Sidecar {
    fn drop(&mut self) {
        docker_quiet(&["rm", "-f", &self.0]);
        docker_quiet(&["volume", "rm", &format!("{}-state", self.0)]);
    }
}

#[cfg(test)]
fn status(name: &str) -> String {
    let output = Command::new("docker")
        .args(["exec", name, "tailscale", "status", "--json"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[cfg(test)]
fn pause() -> bool {
    std::thread::sleep(PAUSE);
    false
}

#[cfg(test)]
fn runs(name: &str) -> bool {
    (0..POLLS).any(|_| status(name).contains("\"BackendState\": \"Running\"") || pause())
}

#[cfg(test)]
fn docker_run(name: &str, mode: &str) -> Command {
    let image = std::env::var("AEGIS_TS_IMAGE").unwrap_or_else(|_| IMAGE.into());
    let volume = format!("{name}-state:/var/lib/tailscale");
    let firewall = format!("TS_DEBUG_FIREWALL_MODE={mode}");
    let mut run = Command::new("docker");
    run.args([
        "run",
        "-d",
        "--name",
        name,
        "--hostname",
        name,
        "-v",
        &volume,
    ])
    .args(GRANTS)
    .args([
        "-e",
        "TS_AUTHKEY",
        "-e",
        "TS_USERSPACE=false",
        "-e",
        &firewall,
    ])
    .args(["-e", "TS_EXTRA_ARGS=--advertise-exit-node", &image]);
    run
}

#[cfg(test)]
fn start(name: &str, mode: &str) {
    let key = std::env::var("AEGIS_TS_AUTHKEY").expect("set AEGIS_TS_AUTHKEY");
    let started = docker_run(name, mode)
        .env("TS_AUTHKEY", key)
        .output()
        .unwrap();
    assert!(started.status.success(), "docker run failed");
}

#[test]
#[ignore = "needs Docker, a kernel with nftables and a tailnet auth key"]
fn an_exit_node_sidecar_in_nftables_mode_runs_without_a_firewall_error() {
    let name = format!("aegis-live-firewall-{}", std::process::id());
    let _sidecar = Sidecar(name.clone());
    start(&name, "nftables");
    assert!(runs(&name), "the node never reached Running");
    let health = status(&name);
    assert!(!health.contains("Table does not exist"), "{health}");
    assert!(!health.contains("ts-input"), "{health}");
}
