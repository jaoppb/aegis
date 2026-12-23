//! Recombines the data key from its shares with the scheme of `HashiCorp` Vault, which `sops` uses:
//! one polynomial over GF(2^8) per byte, each share ending in its `x` coordinate.

use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::engine::error::Error;

/// One share: the `y` values followed by the `x` coordinate, wiped on drop.
pub(super) struct Share(Zeroizing<Vec<u8>>);

impl std::fmt::Debug for Share {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Share(..)")
    }
}

impl Zeroize for Share {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizeOnDrop for Share {}

/// Multiplication in GF(2^8) modulo `x^8 + x^4 + x^3 + x + 1`.
fn multiply(left: u8, right: u8) -> u8 {
    (0..8).rev().fold(0, |sum: u8, bit| {
        let added = 0_u8.wrapping_sub(right.wrapping_shr(bit) & 1) & left;
        let reduced = 0_u8.wrapping_sub(sum.wrapping_shr(7)) & 0x1B;
        added ^ reduced ^ sum.wrapping_add(sum)
    })
}

/// The inverse of a non-zero element, its 254th power.
fn inverse(value: u8) -> u8 {
    (0..253).fold(value, |power, _| multiply(power, value))
}

impl Share {
    pub(super) const fn new(bytes: Zeroizing<Vec<u8>>) -> Self {
        Self(bytes)
    }

    fn point(&self) -> u8 {
        self.0.last().copied().unwrap_or_default()
    }

    /// The Lagrange basis of this share at zero, among `shares`.
    fn basis(&self, shares: &[Self]) -> u8 {
        let others = shares.iter().filter(|other| other.point() != self.point());
        let terms = others.map(|other| self.term(other.point()));
        terms.fold(1, multiply)
    }

    /// The factor the share at `other` contributes to this share's basis.
    fn term(&self, other: u8) -> u8 {
        multiply(other, inverse(self.point() ^ other))
    }

    fn value(&self, position: usize) -> u8 {
        self.0.get(position).copied().unwrap_or_default()
    }
}

/// Whether the shares have one length of at least two and distinct, non-zero points.
fn are_valid(shares: &[Share]) -> bool {
    let length = shares.first().map_or(0, |share| share.0.len());
    let mut points: Vec<u8> = shares.iter().map(Share::point).collect();
    points.sort_unstable();
    points.dedup();
    let distinct = points.len() == shares.len() && !points.contains(&0);
    let sized = length >= 2 && shares.iter().all(|share| share.0.len() == length);
    shares.len() >= 2 && distinct && sized
}

/// The byte at `position` of the secret.
fn at_zero(shares: &[Share], bases: &[u8], position: usize) -> u8 {
    let terms = shares.iter().zip(bases);
    let terms = terms.map(|(share, basis)| multiply(share.value(position), *basis));
    terms.fold(0, |sum, term| sum ^ term)
}

/// The secret the shares were split from.
pub(super) fn combine(shares: &[Share]) -> Result<Zeroizing<Vec<u8>>, Error> {
    are_valid(shares).then_some(()).ok_or(Error::Malformed)?;
    let length = shares.first().map_or(0, |share| share.0.len());
    let bases: Vec<u8> = shares.iter().map(|share| share.basis(shares)).collect();
    let secret = (0..length.saturating_sub(1)).map(|position| at_zero(shares, &bases, position));
    Ok(Zeroizing::new(secret.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share(bytes: &[u8]) -> Share {
        Share::new(Zeroizing::new(bytes.to_vec()))
    }

    #[test]
    fn two_points_of_a_line_give_its_value_at_zero() {
        // The polynomial 0x53 + 0x07*x at x = 1 and x = 2.
        let first = share(&[0x53 ^ 0x07, 1]);
        let second = share(&[0x53 ^ multiply(0x07, 2), 2]);
        assert_eq!(*combine(&[first, second]).unwrap(), vec![0x53]);
    }

    #[test]
    fn every_non_zero_element_has_an_inverse() {
        assert!((1..=255_u8).all(|value| multiply(value, inverse(value)) == 1));
    }

    #[test]
    fn a_single_or_repeated_share_is_refused() {
        assert_eq!(combine(&[share(&[1, 1])]), Err(Error::Malformed));
        let twice = [share(&[1, 1]), share(&[2, 1])];
        assert_eq!(combine(&twice), Err(Error::Malformed));
    }

    #[test]
    fn a_share_hides_its_content_and_wipes_it() {
        let mut secret = share(&[9, 9, 1]);
        assert_eq!(format!("{secret:?}"), "Share(..)");
        secret.zeroize();
        assert!(secret.0.iter().all(|byte| *byte == 0));
    }
}
