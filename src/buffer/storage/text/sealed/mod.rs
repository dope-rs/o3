use std::str;

use crate::buffer::storage::text::packed::ShortError;

pub(super) mod ascii;
pub(super) mod cstrings;
pub(super) mod fields;
pub(super) mod join;
pub(super) mod parts;
pub(super) mod prefix;
pub(super) mod split;

pub(super) unsafe fn split_at(text: &str, at: usize) -> (&str, &str) {
    unsafe { (text.get_unchecked(..at), text.get_unchecked(at..)) }
}

pub(super) fn short(rest: &[u8], offset: usize) -> Result<(&str, &[u8]), ShortError> {
    let Some((&len, tail)) = rest.split_first() else {
        return Err(ShortError::Read {
            offset: 0,
            requested: 1,
            remaining: 0,
        });
    };
    let Some((bytes, tail)) = tail.split_at_checked(usize::from(len)) else {
        return Err(ShortError::Read {
            offset: 1,
            requested: usize::from(len),
            remaining: tail.len(),
        });
    };
    let value = str::from_utf8(bytes).map_err(ShortError::Utf8)?;
    if let Some(at) = bytes.iter().position(|byte| *byte == 0) {
        return Err(ShortError::Nul(offset + 1 + at));
    }
    Ok((value, tail))
}
