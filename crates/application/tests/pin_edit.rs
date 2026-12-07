//! Rewriting one pin of the `[images]` table of an `aegis.toml` in place.

use aegis_application::{PinEdit, PinEditError};
use aegis_domain::{ComposeSource, ImageRef, Sidecar};

#[cfg(test)]
fn edit(sidecar: Sidecar, from: &str, onto: &str) -> PinEdit {
    PinEdit::new(
        sidecar,
        ImageRef::new(from).unwrap(),
        ImageRef::new(onto).unwrap(),
    )
}

#[cfg(test)]
fn applied(edit: &PinEdit, text: &str) -> Result<String, PinEditError> {
    let source = ComposeSource::new(text);
    edit.apply(&source).map(|done| done.as_str().to_owned())
}

const FILE: &str = "# fleet\n[images]\ntailscale = \"tailscale/tailscale:v1\" # keep\ncaddy = 'caddy:2.1'\n\n[images.updates]\npolicy = \"minor\"\n\n[updates]\ncaddy = \"caddy:9\"\n";

#[test]
fn only_the_value_of_the_pin_changes() {
    let moved = edit(
        Sidecar::Tailscale,
        "tailscale/tailscale:v1",
        "tailscale/tailscale:v2",
    );
    let text = applied(&moved, FILE).unwrap();
    let expected = FILE.replace("tailscale:v1\"", "tailscale:v2\"");
    assert_eq!(text, expected);
}

#[test]
fn a_single_quoted_pin_keeps_its_quotes() {
    let moved = edit(Sidecar::Caddy, "caddy:2.1", "caddy:2.2");
    let text = applied(&moved, FILE).unwrap();
    assert!(text.contains("caddy = 'caddy:2.2'\n"));
    assert!(text.contains("caddy = \"caddy:9\""));
}

#[test]
fn a_pin_that_is_not_the_checked_one_is_refused() {
    let moved = edit(Sidecar::Caddy, "caddy:2.0", "caddy:2.2");
    assert_eq!(applied(&moved, FILE), Err(PinEditError::Changed));
}

#[test]
fn a_file_without_an_images_table_is_refused() {
    let moved = edit(Sidecar::Caddy, "caddy:2.1", "caddy:2.2");
    assert_eq!(applied(&moved, "[updates]\n"), Err(PinEditError::NoImages));
}

#[test]
fn a_table_that_does_not_pin_the_sidecar_is_refused() {
    let moved = edit(Sidecar::Caddy, "caddy:2.1", "caddy:2.2");
    let text = "[images]\ntailscale = \"tailscale/tailscale:v1\"\n";
    assert_eq!(applied(&moved, text), Err(PinEditError::PinNotFound));
}

#[test]
fn a_value_with_an_escape_is_refused() {
    let moved = edit(Sidecar::Caddy, "caddy:2.1", "caddy:2.2");
    let text = "[images]\ncaddy = \"caddy\\u003a2.1\"\n";
    assert_eq!(applied(&moved, text), Err(PinEditError::Unsupported));
}
