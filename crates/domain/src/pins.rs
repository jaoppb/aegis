//! The images an operator pins for the sidecars Aegis adds, by tag.

use crate::image::Image;
use crate::value::{ImageRef, ValueError};

/// The sidecar images an `aegis.toml` pins: the tailscale sidecar and the reverse proxy. An image
/// that is not pinned is the one Aegis ships with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImagePins {
    tailscale: Option<ImageRef>,
    caddy: Option<ImageRef>,
}

impl ImagePins {
    /// Pins that pin nothing.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            tailscale: None,
            caddy: None,
        }
    }

    /// Pins that pin `tailscale` and `caddy`, each when it is given.
    #[must_use]
    pub const fn pinning(tailscale: Option<ImageRef>, caddy: Option<ImageRef>) -> Self {
        Self { tailscale, caddy }
    }

    /// The same pins that also pin the tailscale sidecar to `image`.
    #[must_use]
    pub fn with_tailscale(self, image: ImageRef) -> Self {
        Self {
            tailscale: Some(image),
            ..self
        }
    }

    /// The same pins that also pin the reverse proxy to `image`.
    #[must_use]
    pub fn with_caddy(self, image: ImageRef) -> Self {
        Self {
            caddy: Some(image),
            ..self
        }
    }

    /// The pinned tailscale sidecar image, if any.
    #[must_use]
    pub const fn tailscale(&self) -> Option<&ImageRef> {
        self.tailscale.as_ref()
    }

    /// The pinned reverse proxy image, if any.
    #[must_use]
    pub const fn caddy(&self) -> Option<&ImageRef> {
        self.caddy.as_ref()
    }

    /// Whether nothing is pinned.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.tailscale.is_none() && self.caddy.is_none()
    }

    /// These pins, with `fallback` supplying every image these leave unpinned.
    #[must_use]
    pub fn or(&self, fallback: &Self) -> Self {
        Self {
            tailscale: self
                .tailscale
                .clone()
                .or_else(|| fallback.tailscale.clone()),
            caddy: self.caddy.clone().or_else(|| fallback.caddy.clone()),
        }
    }
}

/// A sidecar image `text` that names its tag: a digest may follow it, but a bare name and the
/// `latest` tag are refused, because an image that moves is no pin.
///
/// # Errors
///
/// Returns a [`ValueError`] when `text` is not a valid image reference, names no tag or names
/// `latest`.
pub fn pinned_image(text: &str) -> Result<ImageRef, ValueError> {
    let reference = ImageRef::new(text)?;
    let image = Image::parse(&reference).map_err(|_| ValueError::BadImageTag)?;
    let tagged = text.split('@').next().is_some_and(|named| {
        named
            .rsplit_once(':')
            .is_some_and(|(_, tag)| !tag.contains('/'))
    });
    if !tagged || image.tag().as_str() == "latest" {
        return Err(ValueError::BadImageTag);
    }
    Ok(reference)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(text: &str) -> ImageRef {
        ImageRef::new(text).unwrap()
    }

    #[test]
    fn nothing_is_pinned_by_default() {
        assert!(ImagePins::default().is_empty());
    }

    #[test]
    fn a_pin_wins_over_the_fallback_and_an_unpinned_image_takes_it() {
        let pins = ImagePins::default().with_caddy(image("caddy:2.12.0"));
        let fallback = ImagePins::default()
            .with_caddy(image("caddy:2.0.0"))
            .with_tailscale(image("tailscale/tailscale:v1.0.0"));
        let merged = pins.or(&fallback);
        assert_eq!(merged.caddy(), Some(&image("caddy:2.12.0")));
        assert_eq!(
            merged.tailscale(),
            Some(&image("tailscale/tailscale:v1.0.0"))
        );
    }

    #[test]
    fn a_tagged_image_may_pin_a_digest() {
        let text = "caddy:2.11.9@sha256:abcdef0123";
        assert_eq!(pinned_image(text), Ok(image(text)));
    }

    #[test]
    fn a_registry_with_a_port_and_a_tag_is_pinned() {
        let text = "registry.local:5000/tailscale/tailscale:v1.104.7";
        assert_eq!(pinned_image(text), Ok(image(text)));
    }

    fn refused(text: &str) {
        assert_eq!(pinned_image(text), Err(ValueError::BadImageTag), "{text}");
    }

    #[test]
    fn a_bare_name_the_latest_tag_and_a_digest_alone_are_refused() {
        refused("caddy");
        refused("caddy:latest");
        refused("caddy@sha256:abcdef0123");
        refused("registry.local:5000/caddy");
    }

    #[test]
    fn a_reference_with_a_variable_is_refused() {
        assert_eq!(pinned_image("caddy:${TAG}"), Err(ValueError::BadImageTag));
    }
}
