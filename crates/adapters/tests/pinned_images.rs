//! The images Aegis pins must exist on their registry: a missing tag would only fail on a live
//! host. It is ignored because it needs network; `just images-check` (part of `just check` and
//! CI) runs it. It lives here because this crate's tests already shell out to `docker`. It checks
//! that the tag resolves, not its platforms or its digest.

use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use aegis_application::PINNED_IMAGES;

/// Anonymous registry reads can fail for a moment (rate limit, network), so each image is tried
/// a few times before it is reported.
const ATTEMPTS: u32 = 3;
const PAUSE: Duration = Duration::from_secs(5);

#[test]
#[ignore = "talks to the registries: run it with `just images-check`"]
fn every_pinned_image_resolves_on_its_registry() {
    let failures: Vec<String> = PINNED_IMAGES
        .iter()
        .filter_map(|image| {
            resolve(image)
                .err()
                .map(|reason| format!("{image}: {reason}"))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "images that do not resolve:\n{}",
        failures.join("\n")
    );
}

fn resolve(image: &str) -> Result<(), String> {
    let mut outcome = inspect(image);
    for _ in 1..ATTEMPTS {
        outcome = outcome.or_else(|_| inspect_later(image));
    }
    outcome
}

fn inspect_later(image: &str) -> Result<(), String> {
    sleep(PAUSE);
    inspect(image)
}

fn inspect(image: &str) -> Result<(), String> {
    let output = Command::new("docker")
        .args(["manifest", "inspect", image])
        .output()
        .map_err(|error| format!("cannot run `docker`: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!("{}: {}", output.status, stderr.trim()))
}
