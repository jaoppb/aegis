//! Recovers the data key: each key group opens one share of it, and several shares are recombined.

use std::io::Read;

use age::armor::ArmoredReader;
use zeroize::Zeroizing;

use crate::engine::error::Error;
use crate::engine::metadata::{KeyGroup, KeyGroups};
use crate::engine::sealed::DataKey;
use crate::engine::shamir::{self, Share};

/// The longest data key or share: 32 bytes and one coordinate.
const PAYLOAD_LIMIT: u64 = 33;

/// The bytes an armored age file holds, when one of `identities` opens it.
fn unwrap_one(armored: &str, identities: &[&dyn age::Identity]) -> Option<Zeroizing<Vec<u8>>> {
    let decryptor = age::Decryptor::new(ArmoredReader::new(armored.as_bytes())).ok()?;
    let reader = decryptor.decrypt(identities.iter().copied()).ok()?;
    let mut payload = Zeroizing::new(Vec::with_capacity(64));
    reader.take(PAYLOAD_LIMIT).read_to_end(&mut payload).ok()?;
    Some(payload)
}

/// The share of `group` opened by the first of its entries that one of `identities` opens.
fn open_group(group: &KeyGroup, identities: &[&dyn age::Identity]) -> Option<Zeroizing<Vec<u8>>> {
    let entries = group.wrapped().iter();
    let mut entries = entries;
    entries.find_map(|armored| unwrap_one(armored, identities))
}

/// The data key of a file whose groups are `keys`.
pub(super) fn recover(
    keys: &KeyGroups,
    identities: &[&dyn age::Identity],
) -> Result<DataKey, Error> {
    let groups = keys.groups().iter();
    let mut opened: Vec<_> = groups
        .filter_map(|group| open_group(group, identities))
        .collect();
    if keys.groups().len() == 1 {
        let whole = opened.pop().ok_or(Error::NotForThisKey)?;
        return DataKey::from_slice(&whole);
    }
    if opened.is_empty() {
        return Err(Error::NotForThisKey);
    }
    (opened.len() >= keys.threshold())
        .then_some(())
        .ok_or(Error::ThresholdNotMet)?;
    let shares: Vec<Share> = opened.into_iter().map(Share::new).collect();
    DataKey::from_slice(&shamir::combine(&shares)?)
}
