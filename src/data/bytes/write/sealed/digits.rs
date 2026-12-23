use crate::proof::decimal;
use std::mem;

/// a sign, seventeen digits, a point, a power, and sixteen more
pub(super) const REAL: usize = 48;

const HALF: u64 = 100_000_000;
const WHOLE: u64 = HALF * HALF;
const ZEROS: u128 = u128::from_le_bytes([b'0'; 16]);

/// bytes that `wide` may touch behind a number of so many letters at most
pub(super) const fn slack(letters: usize) -> usize {
    if letters > 9 {
        21usize.saturating_sub(letters)
    } else {
        2
    }
}

#[inline(always)]
fn put<const K: usize>(to: &mut [mem::MaybeUninit<u8>], at: usize, text: [u8; K]) {
    to[at..][..K].write_copy_of_slice(&text);
}

/// into the room for the widest number of this kind and its `slack`
#[inline(always)]
pub(super) fn wide(to: &mut [mem::MaybeUninit<u8>], minus: bool, mass: u64) -> usize {
    if minus {
        to[0].write(b'-');
    }
    let sign = usize::from(minus);
    let to = &mut to[sign..];
    sign + if mass < 1_000_000 {
        few(to, mass)
    } else if let Some(to) = to.first_chunk_mut() {
        many(to, mass)
    } else {
        0
    }
}

/// up to six digits
#[inline(always)]
fn few(to: &mut [mem::MaybeUninit<u8>], mass: u64) -> usize {
    if mass < 1000 {
        return head(to, mass);
    }
    let count = head(to, mass / 1000);
    put(to, count, decimal::Figures::group(mass % 1000));
    count + 3
}

#[inline(always)]
fn head(to: &mut [mem::MaybeUninit<u8>], mass: u64) -> usize {
    let (text, count) = decimal::Figures::lead(mass);
    put(to, 0, text);
    count as usize
}

/// from seven digits on: twenty bytes hold every number of 64 bits
#[inline(never)]
fn many(to: &mut [mem::MaybeUninit<u8>; 20], mass: u64) -> usize {
    if mass < 1_000_000_000 {
        let (high, both) = (mass / 1_000_000, mass / 1000);
        let count = head(to, high);
        put(to, count, decimal::Figures::group(both - high * 1000));
        put(to, count + 3, decimal::Figures::group(mass - both * 1000));
        return count + 6;
    }
    if mass < WHOLE {
        let count = count(mass);
        put(to, 0, (digits(mass) >> (128 - 8 * count)).to_le_bytes());
        return count;
    }
    let count = few(to, mass / WHOLE);
    put(to, count, digits(mass % WHOLE).to_le_bytes());
    count + 16
}

#[inline(always)]
fn digits(mass: u64) -> u128 {
    u128::from(eight(mass / HALF)) | u128::from(eight(mass % HALF)) << 64
}

#[inline(always)]
fn eight(few: u64) -> u64 {
    let (high, both) = (few / 1_000_000, few / 1000);
    let (middle, low) = (both - high * 1000, few - both * 1000);
    let high = u16::from_le_bytes(decimal::Printer::<u8>::PAIRS[high as usize]);
    let middle = u32::from_le_bytes(decimal::Figures::group(middle)) & 0xff_ffff;
    let low = u32::from_le_bytes(decimal::Figures::group(low));
    u64::from(high) | u64::from(middle) << 16 | u64::from(low) << 40
}

#[inline(always)]
fn count(mass: u64) -> usize {
    decimal::Printer::new(mass).width().get()
}

#[inline(always)]
pub(in crate::data::bytes::write) fn places<const N: usize>(part: u64) -> ([u8; 16], usize) {
    let text = if N > 8 {
        digits(part * const { 10u64.pow(16usize.saturating_sub(N) as u32) })
    } else {
        let part = part * const { 10u64.pow(8usize.saturating_sub(N) as u32) };
        u128::from(eight(part)) | ZEROS >> 64 << 64
    };
    let zeros = (text ^ ZEROS).leading_zeros() / 8;
    (text.to_le_bytes(), 16 - zeros as usize)
}

#[inline(never)]
pub(super) fn point(to: &mut [mem::MaybeUninit<u8>; REAL], value: decimal::Real) -> usize {
    let (minus, mass, power) = value.split();
    let (top, text) = (mass / WHOLE, digits(mass % WHOLE));
    let (first, count) = (usize::from(top != 0), count(mass));
    let text = text >> (8 * (16 + first - count));
    let whole = count as i32 + power;
    let from = to.as_mut_ptr().cast::<u8>();
    // SAFETY: a sign, seventeen digits, a point, a power and sixteen more are `REAL` bytes
    let end = unsafe {
        from.write(b'-');
        let to = from.add(usize::from(minus));
        let sixteen = |to: *mut u8, text: u128| to.cast::<[u8; 16]>().write(text.to_le_bytes());
        let all = |to: *mut u8| {
            to.write(b'0' + top as u8);
            sixteen(to.add(first), text);
            to.add(count)
        };
        let split = |whole: usize| {
            all(to);
            let to = to.add(whole);
            to.write(b'.');
            sixteen(to.add(1), text >> (8 * (whole - first)));
        };
        if whole > 0 && power < 0 {
            split(whole as usize);
            to.add(count + 1)
        } else if power >= 0 && whole <= 17 {
            let end = all(to);
            if mass == 0 && minus {
                end.cast::<[u8; 2]>().write(*b".0");
                end.add(2)
            } else {
                sixteen(end, ZEROS);
                end.add(power as usize)
            }
        } else if whole > -5 && power < 0 {
            to.cast::<[u8; 8]>().write(*b"0.000000");
            all(to.add((2 - whole) as usize))
        } else {
            use std::slice::from_raw_parts_mut;
            let is_long = count > 1;
            if is_long {
                split(1);
            } else {
                all(to);
            }
            let end = to.add(count + usize::from(is_long));
            end.cast::<[u8; 2]>().write(*b"e-");
            let power = whole - 1;
            let end = end.add(1 + usize::from(power < 0));
            let room = from_raw_parts_mut(end.cast(), 21);
            end.add(wide(room, false, power.unsigned_abs().into()))
        }
    };
    end.addr() - from.addr()
}
