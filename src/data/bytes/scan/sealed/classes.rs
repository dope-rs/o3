use crate::{
    data::bytes::{
        scan::{
            self,
            sealed::{backend, stops},
        },
        text,
    },
    proof::{outcome, range},
};
use std::mem;

/// a byte of `SET`, without `STRICT` also one beyond ASCII
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(transparent)]
pub struct Class<const SET: u128, const STRICT: bool>(u8);

impl<const SET: u128> Class<SET, true> {
    #[inline(always)]
    pub fn fence<const END: u8>(word: &[u8; 16]) -> scan::Fence {
        use crate::data::bytes::scan::sealed::backend::fence;
        const { assert!(END < 128 && SET >> END & 1 == 0, "an end that is no stop") }
        let (stops, ends) = fence::<SET, END>(word);
        scan::Fence { stops, ends }
    }

    pub const fn lower(self) -> Class<{ scan::ALL }, true> {
        Class(self.0.to_ascii_lowercase())
    }

    /// copies a text, or says at which byte it stopped; `out` has sixteen places more, for what lies behind it
    #[inline(always)]
    pub(in crate::data::bytes) fn carry(
        text: text::Front<'_>,
        out: &mut [mem::MaybeUninit<u8>],
    ) -> Result<(), usize> {
        let (bytes, whole) = text.parts();
        let mut at = 0;
        while let (Some(block), Some(to)) = (
            whole.get(at..).and_then(<[u8]>::first_chunk),
            out[at..].first_chunk_mut(),
        ) {
            let marks = stops::Stops(backend::pass::<SET, true>(block, to));
            let left = bytes.len() - at;
            if left <= 16 && marks.is_behind(left) {
                return Ok(());
            }
            if let Some(stop) = marks.first() {
                return Err(at + stop.get());
            }
            at += 16;
        }
        match Self::short(&bytes[at..], &mut out[at..bytes.len()]) {
            Some(stop) => Err(at + stop),
            None => Ok(()),
        }
    }
}

impl<const SET: u128, const STRICT: bool> Class<SET, STRICT> {
    pub const fn parse(byte: u8) -> Result<Self, outcome::Errant<u8>> {
        let half = if byte & 64 == 0 {
            SET as u64
        } else {
            (SET >> 64) as u64
        };
        let is_set = half >> (byte & 63) & 1 != 0;
        if byte < 128 && is_set || byte >= 128 && !STRICT {
            Ok(Self(byte))
        } else {
            Err(outcome::Errant(byte))
        }
    }

    #[inline]
    fn prefix(input: &[u8]) -> usize {
        let len = input.len();
        let Some(last) = len.checked_sub(16) else {
            return Self::short(input, &mut []).unwrap_or(len);
        };
        let mut at = 0;
        while at < last {
            if let Some(block) = input[at..].first_chunk()
                && let Some(stop) = place(backend::look::<SET, STRICT>(block))
            {
                return at + stop;
            }
            at += 16;
        }
        let mask = input.last_chunk().map_or(0, backend::look::<SET, STRICT>);
        place(mask).map_or(len, |stop| last + stop)
    }

    /// where fewer than sixteen stop, the first and the last ones side by side; `out` is as long or empty
    #[inline(always)]
    pub(in crate::data::bytes) fn short(
        input: &[u8],
        out: &mut [mem::MaybeUninit<u8>],
    ) -> Option<usize> {
        use crate::data::bytes::scan::sealed::backend::mask;
        let len = input.len();
        if let (Some(head), Some(last)) = (input.first_chunk(), input.last_chunk()) {
            put(out, head, last);
            let (head, last) = (u64::from_le_bytes(*head), u64::from_le_bytes(*last));
            let word = u128::from(head) | u128::from(last) << 64;
            return match place(mask::<SET, STRICT>(word))? {
                stop @ ..8 => Some(stop),
                stop => Some(len + stop - 16),
            };
        }
        let (word, half) =
            if let (Some(head), Some(last)) = (input.first_chunk(), input.last_chunk()) {
                put(out, head, last);
                let (head, last) = (u32::from_le_bytes(*head), u32::from_le_bytes(*last));
                (u64::from(head) | u64::from(last) << 32, 4)
            } else if let ([head, ..], [.., last]) = (input, input) {
                let middle = input[len / 2];
                put(out, &[*head], &[*last]);
                if let Some(to) = out.get_mut(len / 2) {
                    to.write(middle);
                }
                let word = u32::from_le_bytes([*head, middle, *last, *last]);
                (u64::from(word) | u64::from(word) << 32, 8)
            } else {
                return None;
            };
        let word = u128::from(word) | u128::from(word) << 64;
        match place(mask::<SET, STRICT>(word))? {
            stop if stop < half => Some(stop),
            stop => Some(len + stop - 8),
        }
    }

    /// copies a block, and says where it stops
    #[inline(always)]
    pub(in crate::data::bytes) fn pass(
        block: &[u8; 16],
        to: &mut [mem::MaybeUninit<u8>; 16],
    ) -> scan::Stops {
        stops::Stops(backend::pass::<SET, STRICT>(block, to))
    }

    #[inline(always)]
    pub fn stops(word: &[u8; 16]) -> scan::Stops {
        stops::Stops(backend::look::<SET, STRICT>(word))
    }

    #[inline(always)]
    pub fn block(text: &[u8; 64]) -> u64 {
        backend::block::<SET, STRICT>(text.as_chunks().0.iter())
    }

    #[inline(always)]
    pub fn few(text: range::Slice<'_, 64>) -> u64 {
        let text = text.bytes();
        let len = text.len() as u32;
        if let (Some(low), Some(high)) = (text.first_chunk::<32>(), text.last_chunk::<32>()) {
            let words = low.as_chunks().0.iter().chain(high.as_chunks().0);
            let marks = backend::block::<SET, STRICT>(words);
            return u64::from(marks as u32) | (marks >> 32).unbounded_shl(len - 32);
        }
        if let (Some(low), Some(high)) = (text.first_chunk(), text.last_chunk()) {
            let marks = backend::block::<SET, STRICT>([low, high].into_iter());
            return u64::from(marks as u16) | (marks >> 16 & 0xffff) << (len - 16);
        }
        let word = range::Slice::<16>::prefix(text).word(0);
        backend::block::<SET, STRICT>([&word.to_le_bytes()].into_iter()) & !(u64::MAX << len)
    }

    pub fn cut(input: &[u8]) -> (&[u8], &[u8]) {
        // SAFETY: the prefix is a part of this input
        unsafe { input.split_at_unchecked(Self::prefix(input)) }
    }

    pub fn split(input: &str) -> (&str, &str) {
        let at = Self::prefix(input.as_bytes());
        // SAFETY: the prefix ends with the input or in front of a character
        unsafe { (input.get_unchecked(..at), input.get_unchecked(at..)) }
    }
}

#[inline(always)]
fn place(mask: u64) -> Option<usize> {
    use crate::data::bytes::scan::Stop;
    stops::Stops(mask).first().map(Stop::get)
}

#[inline(always)]
fn put<const N: usize>(out: &mut [mem::MaybeUninit<u8>], head: &[u8; N], last: &[u8; N]) {
    if let Some(to) = out.first_chunk_mut::<N>() {
        to.write_copy_of_slice(head);
    }
    if let Some(to) = out.last_chunk_mut::<N>() {
        to.write_copy_of_slice(last);
    }
}
