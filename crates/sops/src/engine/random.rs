//! Random bytes from the operating system.

use zeroize::Zeroizing;

use crate::engine::error::Error;

/// `LENGTH` random bytes, wiped on drop.
pub(super) fn bytes<const LENGTH: usize>() -> Result<Zeroizing<[u8; LENGTH]>, Error> {
    let mut buffer = Zeroizing::new([0_u8; LENGTH]);
    getrandom::fill(buffer.as_mut_slice()).map_err(|_| Error::Random)?;
    Ok(buffer)
}
