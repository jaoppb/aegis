//! The plaintext, assembled in a buffer allocated once at its exact size.

use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// The decrypted text of a file, wiped on drop.
pub struct Plaintext(Zeroizing<String>);

impl std::fmt::Debug for Plaintext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Plaintext(..)")
    }
}

impl Zeroize for Plaintext {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizeOnDrop for Plaintext {}

impl Plaintext {
    pub(super) const fn new(text: Zeroizing<String>) -> Self {
        Self(text)
    }

    /// The text.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The text, moved out without a copy; the caller now owns its wiping.
    #[must_use]
    pub fn into_string(mut self) -> String {
        std::mem::take(&mut *self.0)
    }

    /// The plaintext `render` writes, into one allocation sized by writing it once into a counter.
    pub(super) fn render(render: impl Fn(&mut dyn Sink)) -> Self {
        let mut length = Length(0);
        render(&mut length);
        let mut text = Zeroizing::new(String::with_capacity(length.0));
        render(&mut *text);
        Self::new(text)
    }
}

/// Something the pieces of a plaintext are written into.
pub(super) trait Sink {
    fn put(&mut self, piece: &str);
}

impl Sink for String {
    fn put(&mut self, piece: &str) {
        self.push_str(piece);
    }
}

/// Counts the bytes instead of keeping them.
struct Length(usize);

impl Sink for Length {
    fn put(&mut self, piece: &str) {
        self.0 = self.0.saturating_add(piece.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buffer_is_allocated_at_its_exact_size_and_handed_off_without_growing() {
        let pieces = ["A=1\n", "B=two\n"];
        let text = Plaintext::render(|sink| pieces.iter().for_each(|piece| sink.put(piece)));
        let capacity = text.0.capacity();
        assert_eq!(capacity, text.expose().len());
        assert_eq!(text.into_string().capacity(), capacity);
    }

    #[test]
    fn the_plaintext_hides_its_content_and_wipes_it() {
        let mut text = Plaintext::render(|sink| sink.put("hunter2"));
        assert_eq!(format!("{text:?}"), "Plaintext(..)");
        text.zeroize();
        assert_eq!(text.expose(), "");
    }
}
