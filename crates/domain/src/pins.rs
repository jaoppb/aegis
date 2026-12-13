//! The images an operator pins for the sidecars Aegis adds, by tag.

use crate::image::Image;
use crate::updates::{Selection, UpdateRule};
use crate::value::{ImageRef, ValueError};

/// A sidecar Aegis adds to a stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sidecar {
    /// The tailscale node of the stack.
    Tailscale,
    /// The reverse proxy in front of the stack's routes.
    Caddy,
}

impl Sidecar {
    /// The key of `[images]` that pins this sidecar's image.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Tailscale => "tailscale",
            Self::Caddy => "caddy",
        }
    }
}

/// The sidecar images an `aegis.toml` pins: the tailscale sidecar and the reverse proxy.
///
/// An image that is not pinned is the one Aegis ships with. The pins carry the rule that keeps
/// them current: the `[images.updates]` of the file that holds them, manual unless it says
/// otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePins {
    tailscale: Option<ImageRef>,
    caddy: Option<ImageRef>,
    updates: UpdateRule,
}

impl Default for ImagePins {
    fn default() -> Self {
        Self::none()
    }
}

impl ImagePins {
    /// Pins that pin nothing.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            tailscale: None,
            caddy: None,
            updates: UpdateRule::new(Selection::Manual),
        }
    }

    /// Pins that pin `tailscale` and `caddy`, each when it is given.
    #[must_use]
    pub const fn pinning(tailscale: Option<ImageRef>, caddy: Option<ImageRef>) -> Self {
        Self {
            tailscale,
            caddy,
            updates: UpdateRule::new(Selection::Manual),
        }
    }

    /// The same pins, kept current under `updates`.
    #[must_use]
    pub fn with_updates(self, updates: UpdateRule) -> Self {
        Self { updates, ..self }
    }

    /// The rule that keeps these pins current.
    #[must_use]
    pub const fn updates(&self) -> &UpdateRule {
        &self.updates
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

    /// The pinned image of `sidecar`, if any.
    #[must_use]
    pub const fn pin_for(&self, sidecar: Sidecar) -> Option<&ImageRef> {
        match sidecar {
            Sidecar::Tailscale => self.tailscale(),
            Sidecar::Caddy => self.caddy(),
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

    /// These pins, with `fallback` supplying every image these leave unpinned. The rule stays
    /// these pins' own.
    #[must_use]
    pub fn or_fallback(&self, fallback: &Self) -> Self {
        Self {
            tailscale: self
                .tailscale
                .clone()
                .or_else(|| fallback.tailscale.clone()),
            caddy: self.caddy.clone().or_else(|| fallback.caddy.clone()),
            updates: self.updates.clone(),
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
        let merged = pins.or_fallback(&fallback);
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
