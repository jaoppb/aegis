//! The path of the restore routes: a host, a stack, a volume and, for one archive, its file name.

use aegis_application::RestoreTarget;
use aegis_domain::{Archive, HostName, StackName, VolumeName};
use axum::http::StatusCode;
use serde::Deserialize;

use super::refusal::Refusal;

fn malformed(error: &impl std::fmt::Display) -> Refusal {
    Refusal::new(StatusCode::BAD_REQUEST, error)
}

/// The `{host}`, `{stack}` and `{volume}` of a restore route.
#[derive(Debug, Deserialize)]
pub(super) struct VolumeAddress {
    host: String,
    stack: String,
    volume: String,
}

impl VolumeAddress {
    /// The host, when the name is valid.
    pub(super) fn host(&self) -> Result<HostName, Refusal> {
        HostName::new(&self.host).map_err(|error| malformed(&error))
    }

    /// The stack and the volume, when the names are valid.
    pub(super) fn target(&self) -> Result<RestoreTarget, Refusal> {
        let stack = StackName::new(&self.stack).map_err(|error| malformed(&error))?;
        let volume = VolumeName::new(&self.volume).map_err(|error| malformed(&error))?;
        Ok(RestoreTarget::new(stack, volume))
    }
}

/// The `{host}`, `{stack}`, `{volume}` and `{archive}` of the route of one archive.
#[derive(Debug, Deserialize)]
pub(super) struct ArchiveAddress {
    #[serde(flatten)]
    volume: VolumeAddress,
    archive: String,
}

impl ArchiveAddress {
    /// The volume the archive is of.
    pub(super) const fn volume(&self) -> &VolumeAddress {
        &self.volume
    }

    /// The archive its file name stands for.
    pub(super) fn archive(&self) -> Result<Archive, Refusal> {
        Archive::parse(&self.archive)
            .ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, &"that is not an archive name"))
    }
}
