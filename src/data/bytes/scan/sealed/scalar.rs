use std::mem;

pub(super) const STEP: usize = 1;

fn stops<const SET: u128, const STRICT: bool>(word: &[u8; 16]) -> u64 {
    word.iter().rev().fold(0, |stops, byte| {
        use crate::data::bytes::scan::Class;
        stops << 1 | u64::from(Class::<SET, STRICT>::parse(*byte).is_err())
    })
}

pub(super) fn mask<const SET: u128, const STRICT: bool>(bits: u128) -> u64 {
    stops::<SET, STRICT>(&bits.to_le_bytes())
}

pub(super) fn look<const SET: u128, const STRICT: bool>(word: &[u8; 16]) -> u64 {
    stops::<SET, STRICT>(word)
}

pub(super) fn fence<const SET: u128, const END: u8>(word: &[u8; 16]) -> (u64, u64) {
    let ends = word.iter().rev();
    let ends = ends.fold(0, |ends, byte| ends << 1 | u64::from(*byte == END));
    (stops::<SET, true>(word), ends)
}

pub(super) fn pass<const SET: u128, const STRICT: bool>(
    block: &[u8; 16],
    to: &mut [mem::MaybeUninit<u8>; 16],
) -> u64 {
    to.write_copy_of_slice(block);
    stops::<SET, STRICT>(block)
}

pub(super) fn block<'a, const SET: u128, const STRICT: bool>(
    words: impl Iterator<Item = &'a [u8; 16]>,
) -> u64 {
    words.enumerate().fold(0, |all, (at, word)| {
        all | stops::<SET, STRICT>(word) << (16 * at)
    })
}

pub(super) fn is_plain<'a>(mut words: impl Iterator<Item = &'a [u8; 16]>) -> bool {
    words.all(|word| word.is_ascii())
}
