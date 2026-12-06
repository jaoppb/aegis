//! Reads the fleet file `aegis/aegis.toml` of the checkout for the sidecar images it pins.

use std::path::Path;

use aegis_application::{BootstrapError, Reason};
use aegis_domain::ImagePins;

use crate::policy;

/// The fleet file inside the checkout.
const FLEET_FILE: &str = "aegis/aegis.toml";

/// The images the fleet file of `checkout` pins: none when the checkout holds no such file.
pub(super) async fn pinned_by(checkout: &Path) -> Result<ImagePins, BootstrapError> {
    let path = checkout.join(FLEET_FILE);
    let text = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ImagePins::none());
        }
        Err(error) => return Err(failed(&format!("cannot read {FLEET_FILE}: {error}"))),
    };
    policy::parse_fleet(&text).map_err(|error| failed(&format!("{FLEET_FILE}: {error}")))
}

fn failed(reason: &str) -> BootstrapError {
    BootstrapError::Fleet(Reason::new(&reason))
}
