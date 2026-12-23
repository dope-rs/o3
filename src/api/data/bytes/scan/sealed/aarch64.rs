use std::{arch::aarch64, mem};

pub(super) const STEP: usize = 4;
const SAME: u32 = 2;
const TWIN: u32 = 3;
const TABLE: u32 = 5;
const INVERSE: u32 = 6;
const MIRROR: u32 = 4;
const LOAD: u32 = 1;
const NEVER: u32 = u32::MAX / 2;

#[derive(Clone, Copy)]
enum Way {
    Compare,
    Run(u8, u8),
    Mirror,
    Table,
    Inverse,
}

type Twin = Option<(u8, u8)>;

struct Plan {
    below: u8,
    fold: u8,
    twins: [Twin; 2],
    rows: u128,
    asks: u128,
    way: Way,
}

impl Plan {
    const fn new<const STRICT: bool>(set: u128) -> Self {
        use crate::data::bytes::scan::sealed::front::Front;
        let out = !set;
        let Front {
            below,
            fold,
            mut left,
        } = Front::new(out);
        let mut plan = Self {
            below: below as u8,
            fold: fold as u8,
            twins: [None; 2],
            rows: 0,
            asks: 0x8040_2010_0804_0201,
            way: Way::Table,
        };
        let mut price = match (below, fold) {
            (128, _) if STRICT => NEVER,
            (0, _) if !STRICT => 0,
            (_, 0) => SAME,
            _ => TWIN,
        };
        let mut count = 0;
        while left != 0 {
            let byte = left.trailing_zeros();
            left ^= 1 << byte;
            let mut bit = 64;
            while bit != 0 && (byte & bit != 0 || left >> (byte | bit) & 1 == 0) {
                bit >>= 1;
            }
            left &= !(1 << (byte | bit));
            price += if bit == 0 { SAME } else { TWIN };
            if count < plan.twins.len() {
                plan.twins[count] = Some((bit as u8, (byte | bit) as u8));
            } else {
                price = NEVER;
            }
            count += 1;
        }
        let mut dead = 0;
        while dead < 8 && (out >> (16 * dead)) as u16 != u16::MAX {
            dead += 1;
        }
        let mut table = TABLE + LOAD;
        if STRICT && dead == 8 {
            plan.way = Way::Inverse;
            table = INVERSE + LOAD;
        } else if STRICT {
            plan.asks |= (0x0101_0101_0101_0101 << dead) << 64;
        }
        if price <= table {
            plan.way = Way::Compare;
        }
        if let Some((start, size)) = Self::run::<STRICT>(out)
            && price > SAME
        {
            plan.way = Way::Run(start, size);
        }
        let rows = if let Way::Inverse = plan.way {
            set
        } else {
            out
        };
        let mut byte = 0;
        while byte < 128 {
            plan.rows |= ((rows >> byte) & 1) << ((byte % 16) * 8 + byte / 16);
            byte += 1;
        }
        if !STRICT
            && price > MIRROR
            && !matches!(plan.way, Way::Run(..))
            && let Some(rows) = Self::mirror(out)
        {
            plan.rows = rows;
            plan.way = Way::Mirror;
        }
        let mut byte = 0;
        while byte < 256 {
            let is_stop = STRICT && byte > 127 || out.unbounded_shr(byte) & 1 != 0;
            assert!(
                plan.is_out::<STRICT>(byte as u8) == is_stop,
                "a plan that is wrong about a byte"
            );
            byte += 1;
        }
        plan
    }

    /// what `select` says of one byte
    const fn is_out<const STRICT: bool>(&self, byte: u8) -> bool {
        match self.way {
            Way::Compare => {
                let folded = byte ^ self.fold;
                let is_below = if STRICT {
                    folded.cast_signed() < self.below.cast_signed()
                } else {
                    folded < self.below
                };
                let [one, two] = self.twins;
                is_below || Self::is_twin(one, byte) || Self::is_twin(two, byte)
            }
            Way::Run(start, size) => byte.wrapping_sub(start) < size,
            Way::Mirror => self.rows.to_le_bytes()[byte as usize % 16] == byte,
            Way::Table | Way::Inverse => {
                let row = self.rows.to_le_bytes()[byte as usize % 16];
                let ask = self.asks.to_le_bytes()[byte as usize / 16];
                (row & ask == 0) == matches!(self.way, Way::Inverse)
            }
        }
    }

    const fn is_twin(twin: Twin, byte: u8) -> bool {
        match twin {
            Some((bit, both)) => byte | bit == both,
            None => false,
        }
    }

    /// under each low half the one byte that has it, or one that has another
    const fn mirror(out: u128) -> Option<u128> {
        let mut rows = [0; 16];
        let mut low = 0;
        while low < 16 {
            rows[low] = low as u8 ^ 1;
            let mut byte = low;
            while byte < 128 {
                if out >> byte & 1 != 0 {
                    if rows[low] % 16 == low as u8 {
                        return None;
                    }
                    rows[low] = byte as u8;
                }
                byte += 16;
            }
            low += 1;
        }
        Some(u128::from_le_bytes(rows))
    }

    const fn run<const STRICT: bool>(out: u128) -> Option<(u8, u8)> {
        let (mut start, mut size, mut runs) = (0, 0, 0);
        let mut byte = 0;
        let mut is_last = STRICT;
        while byte < 256 {
            let is_out = if byte < 128 {
                out >> byte & 1 != 0
            } else {
                STRICT
            };
            size += is_out as u32;
            if is_out && !is_last {
                start = byte;
                runs += 1;
            }
            is_last = is_out;
            byte += 1;
        }
        if runs == 1 && size < 256 {
            Some((start as u8, size as u8))
        } else {
            None
        }
    }
}

struct Codes {
    low: u128,
    high: u128,
}

impl Codes {
    const LAST: u8 = 1 << 3;

    const fn new(set: u128, end: u8) -> Option<Self> {
        let (floor, place) = (end as usize / 16, end as usize % 16);
        let mut bad = [u16::MAX; 16];
        let mut row = 0;
        while row < 8 {
            bad[row] = !(set >> (16 * row)) as u16;
            row += 1;
        }
        bad[floor] &= !(1 << place);
        let mut parts = [0; 3];
        let mut count = 0;
        let mut size = 1;
        while size <= u16::BITS {
            row = 0;
            while row < 16 {
                let row_bad = bad[row];
                if row_bad.count_ones() == size && Self::code(&parts, row_bad).1 != row_bad {
                    if count == parts.len() {
                        return None;
                    }
                    parts[count] = row_bad;
                    count += 1;
                }
                row += 1;
            }
            size += 1;
        }
        let (mut low, mut high) = (0, 0);
        let mut at = 0;
        while at < 16 {
            let mut column = if at == place { Self::LAST } else { 0 };
            let mut part = 0;
            while part < parts.len() {
                column |= ((parts[part] >> at & 1) as u8) << part;
                part += 1;
            }
            let ask = Self::code(&parts, bad[at]).0 | if at == floor { Self::LAST } else { 0 };
            low |= (column as u128 * 17) << (8 * at);
            high |= (ask as u128 * 17) << (8 * at);
            at += 1;
        }
        let mut byte = 0;
        while byte < 256 {
            let lane = low.to_le_bytes()[byte % 16] & high.to_le_bytes()[byte / 16];
            let is_out = byte > 127 || set >> byte & 1 == 0;
            assert!(
                if byte == end as usize {
                    lane == Self::LAST * 17
                } else {
                    (lane % Self::LAST != 0) == is_out && (lane != 0) == is_out
                },
                "a plan that is wrong about a byte"
            );
            byte += 1;
        }
        Some(Self { low, high })
    }

    const fn code(parts: &[u16; 3], bad: u16) -> (u8, u16) {
        let (mut code, mut all) = (0, 0);
        let mut part = 0;
        while part < parts.len() {
            if parts[part] != 0 && parts[part] & !bad == 0 {
                code |= 1 << part;
                all |= parts[part];
            }
            part += 1;
        }
        (code, all)
    }
}

#[inline]
#[target_feature(enable = "neon")]
fn codes(codes: &Codes, word: aarch64::uint8x16_t) -> u64 {
    let low = aarch64::vandq_u8(word, aarch64::vdupq_n_u8(15));
    nibbles(aarch64::vandq_u8(
        aarch64::vqtbl1q_u8(lanes(codes.low), low),
        aarch64::vqtbl1q_u8(lanes(codes.high), aarch64::vshrq_n_u8::<4>(word)),
    ))
}

#[inline]
#[target_feature(enable = "neon")]
fn same(word: aarch64::uint8x16_t, byte: u8) -> u64 {
    nibbles(aarch64::vceqq_u8(word, aarch64::vdupq_n_u8(byte)))
}

#[inline(always)]
pub(super) fn fence<const SET: u128, const END: u8>(word: &[u8; 16]) -> (u64, u64) {
    const ONES: u64 = 0x1111_1111_1111_1111;
    // SAFETY: this backend is built only where neon is there
    unsafe {
        match const { &Codes::new(SET, END) } {
            Some(plan) => (codes(plan, load(word)), ONES * u64::from(Codes::LAST)),
            None => (look::<SET, true>(word), same(load(word), END)),
        }
    }
}

#[inline]
#[target_feature(enable = "neon")]
pub(super) fn lanes(bits: u128) -> aarch64::uint8x16_t {
    use std::arch::aarch64::{vdupq_n_u64, vreinterpretq_u8_u64, vsetq_lane_u64};
    let low = vsetq_lane_u64::<0>(bits as u64, vdupq_n_u64(0));
    vreinterpretq_u8_u64(vsetq_lane_u64::<1>((bits >> 64) as u64, low))
}

#[inline]
#[target_feature(enable = "neon")]
fn load(word: &[u8; 16]) -> aarch64::uint8x16_t {
    lanes(u128::from_le_bytes(*word))
}

#[inline]
#[target_feature(enable = "neon")]
pub(super) fn quads<'a>(words: impl Iterator<Item = &'a [u8; 16]>) -> [aarch64::uint8x16_t; 4] {
    let mut quads = [lanes(0); 4];
    for (quad, word) in quads.iter_mut().zip(words) {
        *quad = load(word);
    }
    quads
}

#[inline]
#[target_feature(enable = "neon")]
fn select<const SET: u128, const STRICT: bool>(word: aarch64::uint8x16_t) -> aarch64::uint8x16_t {
    use std::arch::aarch64::vtstq_u8;
    let plan = const { &Plan::new::<STRICT>(SET) };
    if let Way::Compare = plan.way {
        return compare::<STRICT>(plan, word);
    }
    if let Way::Run(start, size) = plan.way {
        use std::arch::aarch64::vsubq_u8;
        let place = vsubq_u8(word, aarch64::vdupq_n_u8(start));
        return aarch64::vcltq_u8(place, aarch64::vdupq_n_u8(size));
    }
    let low = aarch64::vandq_u8(word, aarch64::vdupq_n_u8(15));
    let row = aarch64::vqtbl1q_u8(lanes(plan.rows), low);
    if let Way::Mirror = plan.way {
        return aarch64::vceqq_u8(row, word);
    }
    let ask = aarch64::vqtbl1q_u8(lanes(plan.asks), aarch64::vshrq_n_u8::<4>(word));
    let found = vtstq_u8(row, ask);
    if let Way::Inverse = plan.way {
        use std::arch::aarch64::vmvnq_u8;
        vmvnq_u8(found)
    } else {
        found
    }
}

#[inline]
#[target_feature(enable = "neon")]
fn compare<const STRICT: bool>(plan: &Plan, word: aarch64::uint8x16_t) -> aarch64::uint8x16_t {
    use std::arch::aarch64::veorq_u8;
    let folded = veorq_u8(word, aarch64::vdupq_n_u8(plan.fold));
    let mut stop = if STRICT {
        use std::arch::aarch64::{vcltq_s8, vdupq_n_s8, vreinterpretq_s8_u8};
        vcltq_s8(
            vreinterpretq_s8_u8(folded),
            vdupq_n_s8(plan.below.cast_signed()),
        )
    } else {
        aarch64::vcltq_u8(folded, aarch64::vdupq_n_u8(plan.below))
    };
    for (bit, byte) in plan.twins.into_iter().flatten() {
        let same = aarch64::vceqq_u8(
            aarch64::vorrq_u8(word, aarch64::vdupq_n_u8(bit)),
            aarch64::vdupq_n_u8(byte),
        );
        stop = aarch64::vorrq_u8(stop, same);
    }
    stop
}

#[inline]
#[target_feature(enable = "neon")]
fn nibbles(lanes: aarch64::uint8x16_t) -> u64 {
    use std::arch::aarch64::{
        vget_lane_u64, vreinterpret_u64_u8, vreinterpretq_u16_u8, vshrn_n_u16,
    };
    let pairs = vshrn_n_u16::<4>(vreinterpretq_u16_u8(lanes));
    vget_lane_u64::<0>(vreinterpret_u64_u8(pairs))
}

#[inline]
#[target_feature(enable = "neon")]
fn eighths<const SET: u128, const STRICT: bool>(
    quads: [aarch64::uint8x16_t; 4],
) -> aarch64::uint8x16_t {
    let weights = lanes(0x8040_2010_0804_0201 << 64 | 0x8040_2010_0804_0201);
    let [a, b, c, d] = quads.map(|word| aarch64::vandq_u8(select::<SET, STRICT>(word), weights));
    aarch64::vpaddq_u8(aarch64::vpaddq_u8(a, b), aarch64::vpaddq_u8(c, d))
}

#[inline]
#[target_feature(enable = "neon")]
fn bits<const SET: u128, const STRICT: bool>(quads: [aarch64::uint8x16_t; 4]) -> u64 {
    use std::arch::aarch64::{vgetq_lane_u64, vreinterpretq_u64_u8};
    let eighths = eighths::<SET, STRICT>(quads);
    vgetq_lane_u64::<0>(vreinterpretq_u64_u8(aarch64::vpaddq_u8(eighths, eighths)))
}

#[inline]
#[target_feature(enable = "neon")]
fn carry<const SET: u128, const STRICT: bool>(
    block: &[u8; 16],
    to: &mut [mem::MaybeUninit<u8>; 16],
) -> u64 {
    let word = load(block);
    // SAFETY: sixteen bytes lie there
    unsafe {
        use std::arch::aarch64::vst1q_u8;
        vst1q_u8(to.as_mut_ptr().cast(), word);
    }
    nibbles(select::<SET, STRICT>(word))
}

#[inline(always)]
pub(super) fn mask<const SET: u128, const STRICT: bool>(bits: u128) -> u64 {
    // SAFETY: this backend is built only where neon is there
    unsafe { nibbles(select::<SET, STRICT>(lanes(bits))) }
}

#[inline(always)]
pub(super) fn look<const SET: u128, const STRICT: bool>(word: &[u8; 16]) -> u64 {
    mask::<SET, STRICT>(u128::from_le_bytes(*word))
}

#[inline(always)]
pub(super) fn pass<const SET: u128, const STRICT: bool>(
    block: &[u8; 16],
    to: &mut [mem::MaybeUninit<u8>; 16],
) -> u64 {
    // SAFETY: this backend is built only where neon is there
    unsafe { carry::<SET, STRICT>(block, to) }
}

#[inline(always)]
pub(super) fn block<'a, const SET: u128, const STRICT: bool>(
    words: impl Iterator<Item = &'a [u8; 16]>,
) -> u64 {
    // SAFETY: this backend is built only where neon is there
    unsafe { bits::<SET, STRICT>(quads(words)) }
}

#[inline]
#[target_feature(enable = "neon")]
fn top<'a>(words: impl Iterator<Item = &'a [u8; 16]>) -> u8 {
    use std::arch::aarch64::vmaxvq_u8;
    let words = words.map(|word| load(word));
    vmaxvq_u8(words.fold(lanes(0), |all, word| aarch64::vorrq_u8(all, word)))
}

#[inline(always)]
pub(super) fn is_plain<'a>(words: impl Iterator<Item = &'a [u8; 16]>) -> bool {
    // SAFETY: this backend is built only where neon is there
    unsafe { top(words) < 128 }
}
