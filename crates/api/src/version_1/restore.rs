//! The restore resources: an operator lists the archives of a volume, reads one and restores it,
//! through the controller, which carries each call to the agent of the host.
//!
//! The archives stay encrypted on the way out and the operator's machine decrypts them: the age
//! identity never leaves it, and the agent receives the plain archive of the volume.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The route that lists the archives of a volume.
///
/// `GET` answers an [`ArchiveListing`]. Statuses: `200`, `400` a malformed name, `403` the caller
/// is not an operator, `404` the controller has no agent for the host or the stack does not declare
/// the volume under `[backup]`, `409` a restore left a safety copy behind that must be dealt with
/// first, `502` the agent cannot be reached.
pub const ARCHIVES_PATH: &str = "/v1/hosts/{host}/stacks/{stack}/volumes/{volume}/archives";

/// The route of one archive, as its file name such as `data-1765000000.tar.age`.
///
/// `GET` streams the encrypted archive. Statuses: as [`ARCHIVES_PATH`], and `404` when the archive
/// does not exist.
pub const ARCHIVE_PATH: &str =
    "/v1/hosts/{host}/stacks/{stack}/volumes/{volume}/archives/{archive}";

/// The route that restores a volume.
///
/// `POST` takes the plain tar archive of the volume as its body and answers a [`Restoration`]
/// (`200`, whatever the outcome: it says what state the stack is in). The agent stops the stack,
/// keeps the old data in a safety volume, puts the archive in the volume, starts the stack and
/// waits for it to be healthy for [`WAIT_HEADER`] seconds, and puts the old data back when it is
/// not. Nothing is touched when the body cannot be read in full. Statuses: as [`ARCHIVES_PATH`],
/// and `400` a body that stops early.
pub const RESTORATIONS_PATH: &str = "/v1/hosts/{host}/stacks/{stack}/volumes/{volume}/restorations";

/// The header that says how many seconds the stack may take to be healthy after a restore.
pub const WAIT_HEADER: &str = "x-aegis-wait-seconds";

/// How long a stack may take to be healthy after a restore when the caller does not say.
pub const DEFAULT_WAIT_SECONDS: u64 = 300;

/// The most seconds the agent waits for a stack to be healthy after a restore.
pub const MAX_WAIT_SECONDS: u64 = 1800;

/// The path of the archives of `volume` of `stack` on `host`.
#[must_use]
pub fn archives_path(host: &str, stack: &str, volume: &str) -> String {
    format!("/v1/hosts/{host}/stacks/{stack}/volumes/{volume}/archives")
}

/// The path of one `archive` among the `archives` of a volume, as [`archives_path`] gives them.
#[must_use]
pub fn archive_path(archives: &str, archive: &str) -> String {
    format!("{archives}/{archive}")
}

/// The path that restores `volume` of `stack` on `host`.
#[must_use]
pub fn restorations_path(host: &str, stack: &str, volume: &str) -> String {
    format!("/v1/hosts/{host}/stacks/{stack}/volumes/{volume}/restorations")
}

/// Whether a volume holds data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Occupancy {
    /// Nothing is in it.
    Empty,
    /// It holds data, which a restore overwrites.
    Occupied,
}

/// The archives of a volume, and whether the volume holds data now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ArchiveListing {
    archives: Vec<String>,
    occupancy: Occupancy,
}

impl ArchiveListing {
    /// The archive file names, newest first, of a volume with `occupancy`.
    #[must_use]
    pub const fn new(archives: Vec<String>, occupancy: Occupancy) -> Self {
        Self {
            archives,
            occupancy,
        }
    }

    /// The archive file names, newest first.
    #[must_use]
    pub fn archives(&self) -> &[String] {
        &self.archives
    }

    /// Whether the volume holds data, which a restore overwrites.
    #[must_use]
    pub const fn occupancy(&self) -> Occupancy {
        self.occupancy
    }
}

/// How a restore ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RestoreOutcome {
    /// The volume holds the archive and the stack runs healthy on it.
    Restored,
    /// The stack was not healthy on the archive, so the old data is back and the stack runs on it.
    RolledBack,
    /// The restore failed; the detail says what state the stack and the volume are in.
    Failed,
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Restoration {
    outcome: RestoreOutcome,
    detail: String,
}

impl Restoration {
    /// A restore that ended as `outcome`, explained by `detail`.
    #[must_use]
    pub fn new<Text: Into<String>>(outcome: RestoreOutcome, detail: Text) -> Self {
        Self {
            outcome,
            detail: detail.into(),
        }
    }

    /// How it ended.
    #[must_use]
    pub const fn outcome(&self) -> RestoreOutcome {
        self.outcome
    }

    /// What state things are in.
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paths_name_the_host_the_stack_and_the_volume() {
        assert_eq!(
            archive_path(&archives_path("box", "vault", "data"), "data-1.tar.age"),
            "/v1/hosts/box/stacks/vault/volumes/data/archives/data-1.tar.age"
        );
        assert_eq!(
            restorations_path("box", "vault", "data"),
            "/v1/hosts/box/stacks/vault/volumes/data/restorations"
        );
    }

    #[test]
    fn an_outcome_is_written_in_snake_case() {
        let rolled = Restoration::new(RestoreOutcome::RolledBack, "back");
        let json = serde_json::to_string(&rolled).unwrap();
        assert_eq!(json, r#"{"outcome":"rolled_back","detail":"back"}"#);
    }

    #[test]
    fn an_unknown_field_of_a_listing_is_ignored() {
        let text = r#"{"archives":[],"occupancy":"empty","extra":1}"#;
        let read: ArchiveListing = serde_json::from_str(text).unwrap();
        assert_eq!(read, ArchiveListing::new(Vec::new(), Occupancy::Empty));
    }

    #[test]
    fn an_unknown_field_of_a_restoration_is_ignored() {
        let text = r#"{"outcome":"restored","detail":"done","extra":1}"#;
        let read: Restoration = serde_json::from_str(text).unwrap();
        assert_eq!(read, Restoration::new(RestoreOutcome::Restored, "done"));
    }
}
