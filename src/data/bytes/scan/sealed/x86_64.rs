use std::{arch::x86_64, mem};

pub(super) const STEP: usize = 1;

#[derive(Clone, Copy)]
struct Span {
    base: i8,
    width: i8,
    twin: i8,
}

struct Plan {
    spans: [Span; 64],
    count: usize,
    invert: bool,
    below: i8,
    fold: i8,
}

impl Plan {
    const fn new<const STRICT: bool>(set: u128) -> Self {
        use crate::data::bytes::scan::sealed::bottom::Bottom;
        let invert = STRICT && (set & !(set << 1)).count_ones() <= (!set & set << 1).count_ones();
        let bottom = Bottom::new(!set);
        let (below, fold, mut bits) = match STRICT {
            true if invert => (0, 0, set),
            true => (bottom.below, bottom.fold, bottom.left),
            false => (0, 0, !set),
        };
        let blank = Span {
            base: 0,
            width: 0,
            twin: 0,
        };
        let mut spans = [blank; 64];
        let mut count = 0;
        while bits != 0 {
            let start = bits.trailing_zeros();
            let width = (bits >> start).trailing_ones();
            bits &= u128::MAX.unbounded_shl(start + width);
            let mut twin = if width == 1 { 64 } else { 0 };
            while twin != 0 && (start & twin != 0 || !Self::is_alone(bits, start | twin)) {
                twin >>= 1;
            }
            if twin != 0 {
                bits ^= 1 << (start | twin);
            }
            spans[count] = Span {
                base: (start | twin) as i8,
                width: width as i8,
                twin: twin as i8,
            };
            count += 1;
        }
        let plan = Self {
            spans,
            count,
            invert,
            below: below as i8,
            fold: fold as i8,
        };
        let mut byte = 0;
        while byte < 256 {
            let is_stop = STRICT && byte > 127 || (!set).unbounded_shr(byte) & 1 != 0;
            assert!(
                plan.is_out::<STRICT>(byte as i8) == is_stop,
                "a plan that is wrong about a byte"
            );
            byte += 1;
        }
        plan
    }

    /// what the vectors say of one byte
    const fn is_out<const STRICT: bool>(&self, byte: i8) -> bool {
        let mut is_hit = if self.below != 0 {
            self.below > byte ^ self.fold
        } else {
            STRICT && !self.invert && byte < 0
        };
        let mut at = 0;
        while at < self.count {
            let Span { base, width, twin } = self.spans[at];
            is_hit |= if width == 1 {
                byte | twin == base
            } else {
                width ^ i8::MIN > byte.wrapping_sub(base ^ i8::MIN)
            };
            at += 1;
        }
        is_hit != self.invert
    }

    const fn is_alone(bits: u128, byte: u32) -> bool {
        (bits >> (byte - 1)) & 7 == 2
    }
}

#[inline]
#[target_feature(enable = "sse2")]
pub(super) fn lanes(bits: u128) -> x86_64::__m128i {
    use std::arch::x86_64::_mm_set_epi64x;
    _mm_set_epi64x((bits >> 64) as i64, bits as i64)
}

#[inline]
#[target_feature(enable = "sse2")]
fn stops<const SET: u128, const STRICT: bool>(bits: u128) -> u64 {
    use std::arch::x86_64::_mm_cmpgt_epi8;
    let plan = const { &Plan::new::<STRICT>(SET) };
    let word = lanes(bits);
    let mut hit = if plan.below != 0 {
        use std::arch::x86_64::_mm_xor_si128;
        let folded = _mm_xor_si128(word, x86_64::_mm_set1_epi8(plan.fold));
        _mm_cmpgt_epi8(x86_64::_mm_set1_epi8(plan.below), folded)
    } else if STRICT && !plan.invert {
        word
    } else {
        lanes(0)
    };
    for &Span { base, width, twin } in &plan.spans[..plan.count] {
        let more = if width == 1 {
            let word = x86_64::_mm_or_si128(word, x86_64::_mm_set1_epi8(twin));
            x86_64::_mm_cmpeq_epi8(word, x86_64::_mm_set1_epi8(base))
        } else {
            use std::arch::x86_64::_mm_sub_epi8;
            let place = _mm_sub_epi8(word, x86_64::_mm_set1_epi8(base ^ i8::MIN));
            _mm_cmpgt_epi8(x86_64::_mm_set1_epi8(width ^ i8::MIN), place)
        };
        hit = x86_64::_mm_or_si128(hit, more);
    }
    let selected = x86_64::_mm_movemask_epi8(hit);
    let selected = if plan.invert { !selected } else { selected };
    u64::from(selected as u16)
}

#[inline(always)]
pub(super) fn mask<const SET: u128, const STRICT: bool>(bits: u128) -> u64 {
    // SAFETY: this backend is built only where sse2 is there
    unsafe { stops::<SET, STRICT>(bits) }
}

#[inline(always)]
pub(super) fn look<const SET: u128, const STRICT: bool>(word: &[u8; 16]) -> u64 {
    mask::<SET, STRICT>(u128::from_le_bytes(*word))
}

/// where one byte stands
#[target_feature(enable = "sse2")]
fn places(bits: u128, byte: u8) -> u64 {
    let byte = x86_64::_mm_set1_epi8(byte.cast_signed());
    let same = x86_64::_mm_cmpeq_epi8(lanes(bits), byte);
    u64::from(x86_64::_mm_movemask_epi8(same) as u16)
}

#[inline(always)]
pub(super) fn fence<const SET: u128, const END: u8>(word: &[u8; 16]) -> (u64, u64) {
    // SAFETY: this backend is built only where sse2 is there
    let ends = unsafe { places(u128::from_le_bytes(*word), END) };
    (look::<SET, true>(word), ends)
}

#[inline(always)]
pub(super) fn pass<const SET: u128, const STRICT: bool>(
    block: &[u8; 16],
    to: &mut [mem::MaybeUninit<u8>; 16],
) -> u64 {
    let block = *block;
    to.write_copy_of_slice(&block);
    look::<SET, STRICT>(&block)
}

#[inline(always)]
pub(super) fn block<'a, const SET: u128, const STRICT: bool>(
    words: impl Iterator<Item = &'a [u8; 16]>,
) -> u64 {
    words.enumerate().fold(0, |stops, (at, word)| {
        stops | look::<SET, STRICT>(word) << (16 * at)
    })
}

#[inline]
#[target_feature(enable = "sse2")]
fn tops<'a>(words: impl Iterator<Item = &'a [u8; 16]>) -> i32 {
    let words = words.map(|word| lanes(u128::from_le_bytes(*word)));
    let all = words.fold(lanes(0), |all, word| x86_64::_mm_or_si128(all, word));
    x86_64::_mm_movemask_epi8(all)
}

#[inline(always)]
pub(super) fn is_plain<'a>(words: impl Iterator<Item = &'a [u8; 16]>) -> bool {
    // SAFETY: this backend is built only where sse2 is there
    unsafe { tops(words) == 0 }
}
