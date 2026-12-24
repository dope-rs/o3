cfg_select! {
    all(target_arch = "aarch64", target_feature = "neon") => {
        #[path = "aarch64.rs"]
        mod backend;
    }
    all(target_arch = "x86_64", target_feature = "sse2") => {
        #[path = "x86_64.rs"]
        mod backend;
    }
    _ => {
        #[path = "scalar.rs"]
        mod backend;
    }
}

const HIGH: u128 = u128::from_le_bytes([128; 16]);

/// the rest of a text from the first block on that is not all ASCII
pub(in crate::data::bytes::scan) fn plain(text: &[u8]) -> &[u8] {
    use crate::data::bytes::scan::sealed::backend::is_plain;
    if let Some(last) = text.last_chunk::<64>() {
        let mut rest = text;
        while let Some((block, tail)) = rest.split_first_chunk::<64>() {
            if !is_plain(block.as_chunks().0.iter()) {
                return rest;
            }
            rest = tail;
        }
        return if is_plain(last.as_chunks().0.iter()) {
            &[]
        } else {
            rest
        };
    }
    let is_plain =
        if let (Some(head), Some(last)) = (text.first_chunk::<32>(), text.last_chunk::<32>()) {
            is_plain(head.as_chunks().0.iter().chain(last.as_chunks().0))
        } else if let (Some(head), Some(last)) = (text.first_chunk(), text.last_chunk()) {
            is_plain([head, last].into_iter())
        } else {
            use crate::proof::range::Slice;
            Slice::<16>::prefix(text).word(0) & HIGH == 0
        };
    if is_plain { &[] } else { text }
}

pub(in crate::data::bytes::scan) fn is_mixed(text: &[u8]) -> bool {
    use crate::data::bytes::scan::sealed::utf8::backend::is_utf8;
    let mut rest = text;
    for _ in 0..4 {
        let Some(tail) = letter(marked(rest)) else {
            return false;
        };
        rest = tail;
        if tail.first().is_some_and(|byte| !byte.is_ascii()) {
            break;
        }
        rest = plain(tail);
        if rest.is_empty() {
            return true;
        }
    }
    is_utf8(rest)
}

/// the text from its first letter of more than one byte on, sixty-four bytes are asked at once
fn marked(text: &[u8]) -> &[u8] {
    use crate::data::bytes::scan::{ALL, Class};
    if let Some(words) = text.first_chunk::<64>() {
        use crate::data::bytes::scan::sealed::backend::block;
        let marks = block::<ALL, true>(words.as_chunks().0.iter());
        if marks != 0 {
            return text.split_at(marks.trailing_zeros() as usize).1;
        }
    }
    Class::<ALL, true>::cut(text).1
}

/// what stands behind the letter at the front, one of more than one byte; three are asked at once
#[inline(always)]
pub(in crate::data::bytes::scan) const fn letter(text: &[u8]) -> Option<&[u8]> {
    const KINDS: u32 = u32::from_le_bytes([0xf0, 0xc0, 0xc0, 0]);
    const THREE: u32 = u32::from_le_bytes([0xe0, 0x80, 0x80, 0]);
    const LEAD: u32 = u32::from_le_bytes([0x0f, 0x20, 0, 0]);
    const HALF: u32 = u32::from_le_bytes([0x0d, 0x20, 0, 0]);
    if let Some(word) = text.first_chunk() {
        let word = u32::from_le_bytes(*word);
        if word & KINDS == THREE && word & LEAD != 0 && word & LEAD != HALF {
            return Some(text.split_at(3).1);
        }
    }
    match text {
        [0xc2..=0xdf, 0x80..=0xbf, rest @ ..]
        | [0xe0, 0xa0..=0xbf, 0x80..=0xbf, rest @ ..]
        | [
            0xe1..=0xec | 0xee..=0xef,
            0x80..=0xbf,
            0x80..=0xbf,
            rest @ ..,
        ]
        | [0xed, 0x80..=0x9f, 0x80..=0xbf, rest @ ..]
        | [0xf0, 0x90..=0xbf, 0x80..=0xbf, 0x80..=0xbf, rest @ ..]
        | [
            0xf1..=0xf3,
            0x80..=0xbf,
            0x80..=0xbf,
            0x80..=0xbf,
            rest @ ..,
        ]
        | [0xf4, 0x80..=0x8f, 0x80..=0xbf, 0x80..=0xbf, rest @ ..] => Some(rest),
        _ => None,
    }
}
