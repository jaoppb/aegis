//! The port that tells whether a process is still on the network namespace of its tailnet sidecar.

use std::future::Future;

/// The tailnet interface of the namespace the process runs in.
///
/// A process that shares the namespace of a sidecar (`network_mode: service:<sidecar>`) keeps it
/// when the sidecar restarts outside Compose, but the interface is gone with the sidecar's
/// `tailscaled`, so the process can no longer serve.
pub trait TailnetLink {
    /// Whether the tailnet interface exists in the namespace of this process.
    fn presence(&self) -> impl Future<Output = Presence> + Send;
}

/// Whether the tailnet interface is listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// The interface exists in the namespace.
    Present,
    /// The interface does not exist in the namespace.
    Absent,
}

/// Whether a [`LinkWatch`] has seen the interface yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Armed {
    Waiting,
    Watching,
}

impl Armed {
    /// What a look at the interface leaves.
    const fn after(self, presence: Presence) -> Self {
        match presence {
            Presence::Present => Self::Watching,
            Presence::Absent => self,
        }
    }
}

/// Notices that the tailnet interface was there and is gone.
///
/// It stays silent until the interface has been seen once, so a node whose namespace never has one
/// (userspace networking) is never reported as lost.
#[derive(Debug)]
pub struct LinkWatch<Link> {
    link: Link,
    armed: Armed,
}

impl<Link: TailnetLink> LinkWatch<Link> {
    /// A watch over `link` that has not seen the interface yet.
    #[must_use]
    pub const fn new(link: Link) -> Self {
        Self {
            link,
            armed: Armed::Waiting,
        }
    }

    /// Look at the interface once: `true` when it was seen before and is gone now.
    pub async fn lost(&mut self) -> bool {
        let presence = self.link.presence().await;
        self.armed = self.armed.after(presence);
        presence == Presence::Absent && self.armed == Armed::Watching
    }
}
