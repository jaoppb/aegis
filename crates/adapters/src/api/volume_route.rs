//! Where a volume's archives and restorations are on the API: a host, a stack and a volume.

use aegis_api::version_1::{archive_path, archives_path, restorations_path};
use aegis_domain::{HostName, StackName, VolumeName};

/// The host, the stack and the volume a restore call is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeRoute {
    host: HostName,
    stack: StackName,
    volume: VolumeName,
}

impl VolumeRoute {
    /// The volume `volume` of the stack `stack` on the host `host`.
    #[must_use]
    pub const fn new(host: HostName, stack: StackName, volume: VolumeName) -> Self {
        Self {
            host,
            stack,
            volume,
        }
    }

    /// The route of the archives of the volume.
    #[must_use]
    pub fn archives(&self) -> String {
        archives_path(
            self.host.as_str(),
            self.stack.as_str(),
            self.volume.as_str(),
        )
    }

    /// The route of one archive of the volume, by its file name.
    #[must_use]
    pub fn archive(&self, name: &str) -> String {
        archive_path(&self.archives(), name)
    }

    /// The route that restores the volume.
    #[must_use]
    pub fn restorations(&self) -> String {
        restorations_path(
            self.host.as_str(),
            self.stack.as_str(),
            self.volume.as_str(),
        )
    }
}
