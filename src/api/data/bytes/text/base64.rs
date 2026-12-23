use crate::{
    data::bytes::write::{self, Scribe as _},
    proof::outcome,
    store,
};

type Decode = outcome::Diverge<usize, outcome::Dearth<usize, usize>>;

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

static BITS: [u8; 256] = {
    let mut bits = [u8::MAX; 256];
    let mut at = 0;
    while at < LETTERS.len() {
        bits[LETTERS[at] as usize] = at as u8;
        at += 1;
    }
    bits
};

/// three bytes in four letters (RFC 4648), the last four filled with `=` where `PAD` says so
///
/// ```
/// use o3::data::bytes::{text::Base64, write::Scribe as _};
///
/// let mut out = String::new();
/// let Ok(()) = out.put((Base64::<true>(b"o3"), (" ", Base64::<false>(b"o3"))));
/// assert_eq!(out, "bzM= bzM");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Base64<'a, const PAD: bool>(pub &'a [u8]);

const fn group(bytes: &[u8]) -> ([u8; 4], usize, &[u8]) {
    let ([a, b, c], count, rest): (_, _, &[u8]) = match bytes {
        [a, b, c, rest @ ..] => ([*a, *b, *c], 4, rest),
        [a, b] => ([*a, *b, 0], 3, &[]),
        [a] => ([*a, 0, 0], 2, &[]),
        [] => ([0; 3], 0, &[]),
    };
    let bits = u32::from_be_bytes([0, a, b, c]);
    let mut letters = [b'='; 4];
    let mut at = 0;
    while at < count {
        letters[at] = LETTERS[(bits >> (18 - 6 * at)) as usize % 64];
        at += 1;
    }
    (letters, count, rest)
}

impl Base64<'_, true> {
    pub const fn spell<const N: usize, const M: usize>(bytes: &[u8; N]) -> [u8; M] {
        const { assert!(M == N.div_ceil(3) * 4, "four letters for three bytes") }
        let mut text = [0; M];
        let (mut left, mut room) = (bytes.as_slice(), text.as_mut_slice());
        while let Some((place, more)) = room.split_first_chunk_mut() {
            (*place, _, left) = group(left);
            room = more;
        }
        text
    }

    /// the bytes at the front of `out`, or where the four letters stand that mean none
    pub fn decode<'o>(text: &[u8], out: &'o mut [u8]) -> Result<&'o mut [u8], Decode> {
        use crate::data::bytes::write::Window;
        let mut room = Window::new(&mut *out);
        let mut left = text;
        while let [a, b, c, d, rest @ ..] = left {
            let (letters, count) = match [*c, *d] {
                [b'=', b'='] if rest.is_empty() => ([*a, *b, b'A', b'A'], 1),
                [c, b'='] if rest.is_empty() => ([*a, *b, c, b'A'], 2),
                [c, d] => ([*a, *b, c, d], 3),
            };
            let bits = letters.map(|letter| u32::from(BITS[usize::from(letter)]));
            let word = bits.iter().fold(0, |word, bits| word << 6 | bits);
            let [_, bytes @ ..] = word.to_be_bytes();
            let (bytes, blank) = bytes.split_at(count);
            if bits.iter().any(|bits| *bits > 63) || blank.iter().any(|byte| *byte != 0) {
                break;
            }
            room.put(bytes).map_err(Decode::Above)?;
            left = rest;
        }
        if left.is_empty() {
            let count = room.count();
            Ok(&mut out[..count])
        } else {
            Err(Decode::Lesser(text.len() - left.len()))
        }
    }
}

impl<const PAD: bool> write::Phrase for Base64<'_, PAD> {
    const TEXT: store::Sealed = store::Sealed(true);

    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        let mut left = self.0;
        while !left.is_empty() {
            let (letters, count);
            (letters, count, left) = group(left);
            out.append(if PAD { &letters } else { &letters[..count] })?;
        }
        Ok(())
    }
}
