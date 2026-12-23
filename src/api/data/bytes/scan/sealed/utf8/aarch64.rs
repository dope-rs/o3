use crate::data::bytes::scan::sealed::backend;
use std::arch::aarch64;

const SHORT: u8 = 1;
const LONG: u8 = 1 << 1;
const OVER3: u8 = 1 << 2;
const LARGE: u8 = 1 << 3;
const SURROGATE: u8 = 1 << 4;
const OVER2: u8 = 1 << 5;
const HUGE: u8 = 1 << 6;
const OVER4: u8 = 1 << 6;
const TAILS: u8 = 1 << 7;
const CARRY: u8 = SHORT | LONG | TAILS;

const LEADS: [u8; 16] = [
    LONG,
    LONG,
    LONG,
    LONG,
    LONG,
    LONG,
    LONG,
    LONG,
    TAILS,
    TAILS,
    TAILS,
    TAILS,
    SHORT | OVER2,
    SHORT,
    SHORT | OVER3 | SURROGATE,
    SHORT | LARGE | HUGE | OVER4,
];
const LOWS: [u8; 16] = [
    CARRY | OVER3 | OVER2 | OVER4,
    CARRY | OVER2,
    CARRY,
    CARRY,
    CARRY | LARGE,
    CARRY | LARGE | HUGE,
    CARRY | LARGE | HUGE,
    CARRY | LARGE | HUGE,
    CARRY | LARGE | HUGE,
    CARRY | LARGE | HUGE,
    CARRY | LARGE | HUGE,
    CARRY | LARGE | HUGE,
    CARRY | LARGE | HUGE,
    CARRY | LARGE | HUGE | SURROGATE,
    CARRY | LARGE | HUGE,
    CARRY | LARGE | HUGE,
];
const NEXTS: [u8; 16] = [
    SHORT,
    SHORT,
    SHORT,
    SHORT,
    SHORT,
    SHORT,
    SHORT,
    SHORT,
    LONG | OVER2 | TAILS | OVER3 | HUGE | OVER4,
    LONG | OVER2 | TAILS | OVER3 | LARGE,
    LONG | OVER2 | TAILS | SURROGATE | LARGE,
    LONG | OVER2 | TAILS | SURROGATE | LARGE,
    SHORT,
    SHORT,
    SHORT,
    SHORT,
];
const OPEN: [u8; 16] = [
    255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0xef, 0xdf, 0xbf,
];

#[inline(never)]
pub(super) fn is_utf8(text: &[u8]) -> bool {
    // SAFETY: this backend is built only where neon is there
    unsafe { is_whole(text) }
}

#[target_feature(enable = "neon")]
fn is_whole(text: &[u8]) -> bool {
    use crate::proof::range::Slice;
    use std::arch::aarch64::vmaxvq_u8;
    let (blocks, tail) = text.as_chunks::<64>();
    let (words, rest) = tail.as_chunks::<16>();
    let open = backend::lanes(u128::from_le_bytes(OPEN));
    let blank = backend::lanes(0);
    let (mut bad, mut cut, mut prior) = (blank, blank, blank);
    for block in blocks {
        use crate::data::bytes::scan::sealed::backend::{is_plain, quads};
        let [a, b, c, d] = quads(block.as_chunks().0.iter());
        if is_plain(block.as_chunks().0.iter()) {
            bad = aarch64::vorrq_u8(bad, cut);
            cut = blank;
        } else {
            bad = aarch64::vorrq_u8(bad, aarch64::vorrq_u8(pairs(prior, a), pairs(a, b)));
            bad = aarch64::vorrq_u8(bad, aarch64::vorrq_u8(pairs(b, c), pairs(c, d)));
            cut = aarch64::vqsubq_u8(d, open);
        }
        prior = d;
    }
    let words = words.iter().map(|word| u128::from_le_bytes(*word));
    for word in words.chain([Slice::<16>::prefix(rest).word(0)]) {
        let word = backend::lanes(word);
        if vmaxvq_u8(word) < 128 {
            bad = aarch64::vorrq_u8(bad, cut);
            cut = blank;
        } else {
            bad = aarch64::vorrq_u8(bad, pairs(prior, word));
            cut = aarch64::vqsubq_u8(word, open);
        }
        prior = word;
    }
    vmaxvq_u8(aarch64::vorrq_u8(bad, cut)) == 0
}

#[target_feature(enable = "neon")]
fn pairs(prior: aarch64::uint8x16_t, word: aarch64::uint8x16_t) -> aarch64::uint8x16_t {
    use std::arch::aarch64::{vandq_u8, vdupq_n_u8, veorq_u8, vextq_u8, vqtbl1q_u8, vshrq_n_u8};
    let lead = vextq_u8::<15>(prior, word);
    let high = vqtbl1q_u8(
        backend::lanes(u128::from_le_bytes(LEADS)),
        vshrq_n_u8::<4>(lead),
    );
    let low = vqtbl1q_u8(
        backend::lanes(u128::from_le_bytes(LOWS)),
        vandq_u8(lead, vdupq_n_u8(15)),
    );
    let next = vqtbl1q_u8(
        backend::lanes(u128::from_le_bytes(NEXTS)),
        vshrq_n_u8::<4>(word),
    );
    let third = aarch64::vqsubq_u8(vextq_u8::<14>(prior, word), vdupq_n_u8(0xe0 - 0x80));
    let fourth = aarch64::vqsubq_u8(vextq_u8::<13>(prior, word), vdupq_n_u8(0xf0 - 0x80));
    let must = vandq_u8(aarch64::vorrq_u8(third, fourth), vdupq_n_u8(0x80));
    veorq_u8(must, vandq_u8(vandq_u8(high, low), next))
}
