//! The sysfs adapter of the [`TailnetLink`] port, and the loop that waits for the link to go.

use std::path::PathBuf;
use std::time::Duration;

use aegis_application::{LinkWatch, Presence, TailnetLink};

/// Where the kernel lists the interfaces of the namespace of the process.
const INTERFACES: &str = "/sys/class/net";

/// The interface `tailscaled` creates when it does not run in userspace mode.
const INTERFACE: &str = "tailscale0";

/// Whether the `tailscale0` interface is listed in the namespace of this process.
#[derive(Debug, Clone)]
pub struct SysfsLink {
    interface: PathBuf,
}

impl Default for SysfsLink {
    fn default() -> Self {
        Self::under(INTERFACES)
    }
}

impl SysfsLink {
    /// A link that looks for `tailscale0` under the interface directory `interfaces`.
    #[must_use]
    pub fn under<Directory: Into<PathBuf>>(interfaces: Directory) -> Self {
        Self {
            interface: interfaces.into().join(INTERFACE),
        }
    }
}

impl TailnetLink for SysfsLink {
    async fn presence(&self) -> Presence {
        match tokio::fs::try_exists(&self.interface).await {
            Ok(false) => Presence::Absent,
            // An unreadable sysfs is not proof that the interface is gone.
            Ok(true) | Err(_) => Presence::Present,
        }
    }
}

/// Return once `watch` sees the interface go, looking every `period`.
pub async fn until_lost<Link: TailnetLink>(mut watch: LinkWatch<Link>, period: Duration) {
    while !watch.lost().await {
        tokio::time::sleep(period).await;
    }
}
