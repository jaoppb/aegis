//! The images Aegis pins must exist on their registry: a missing tag would only fail on a live
//! host. It is ignored because it needs network; `just images-check` (part of `just check` and
//! CI) runs it.

use std::process::Command;

use aegis_application::PINNED_IMAGES;

#[test]
#[ignore = "talks to the registries: run it with `just images-check`"]
fn every_pinned_image_resolves_on_its_registry() {
    let missing: Vec<_> = PINNED_IMAGES
        .iter()
        .filter(|image| !resolves(image))
        .collect();
    assert!(
        missing.is_empty(),
        "images that do not resolve: {missing:?}"
    );
}

fn resolves(image: &str) -> bool {
    Command::new("docker")
        .args(["manifest", "inspect", image])
        .output()
        .is_ok_and(|output| output.status.success())
}
