//! The path of the restore routes: a host, a stack, a volume and, for one archive, its file name.

use aegis_api::version_1::{DEFAULT_WAIT_SECONDS, MAX_WAIT_SECONDS, WAIT_HEADER};
use aegis_application::RestoreTarget;
use aegis_domain::{Archive, HostName, StackName, VolumeName};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;

use super::refusal::Refusal;
use super::volume_route::VolumeRoute;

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

    /// The route the address stands for, when the names are valid.
    pub(super) fn route(&self) -> Result<VolumeRoute, Refusal> {
        let stack = StackName::new(&self.stack).map_err(|error| malformed(&error))?;
        let volume = VolumeName::new(&self.volume).map_err(|error| malformed(&error))?;
        Ok(VolumeRoute::new(self.host()?, stack, volume))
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

    /// The file name of the archive.
    pub(super) fn name(&self) -> &str {
        &self.archive
    }

    /// The archive its file name stands for.
    pub(super) fn archive(&self) -> Result<Archive, Refusal> {
        Archive::parse(&self.archive)
            .ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, &"that is not an archive name"))
    }
}

/// How many seconds the caller lets the restored stack take to be healthy: the default when it says
/// nothing, and never more than [`MAX_WAIT_SECONDS`].
pub(super) fn wait_seconds(headers: &HeaderMap) -> Result<u64, Refusal> {
    let Some(given) = headers.get(WAIT_HEADER) else {
        return Ok(DEFAULT_WAIT_SECONDS);
    };
    let seconds = given
        .to_str()
        .ok()
        .and_then(|text| text.parse::<u64>().ok());
    let seconds = seconds.filter(|count| *count > 0);
    let seconds = seconds.ok_or_else(|| {
        Refusal::new(
            StatusCode::BAD_REQUEST,
            &"the wait is a number of seconds above zero",
        )
    })?;
    Ok(seconds.min(MAX_WAIT_SECONDS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_defaults_and_is_capped() {
        assert_eq!(
            wait_seconds(&HeaderMap::new()).unwrap(),
            DEFAULT_WAIT_SECONDS
        );
        let mut huge = HeaderMap::new();
        huge.insert(WAIT_HEADER, "999999".parse().unwrap());
        assert_eq!(wait_seconds(&huge).unwrap(), MAX_WAIT_SECONDS);
    }

    fn refuses(bad: &str) -> bool {
        let mut headers = HeaderMap::new();
        headers.insert(WAIT_HEADER, bad.parse().unwrap());
        wait_seconds(&headers).is_err()
    }

    #[test]
    fn a_wait_that_is_not_a_positive_number_is_refused() {
        let refused = ["0", "soon", "-1", ""].map(refuses);
        assert_eq!(refused, [true; 4]);
    }
}
