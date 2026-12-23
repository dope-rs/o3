use crate::proof::{self, decimal, range, width};
use std::mem;

/// a number that goes out in decimal letters
#[derive(Debug)]
pub struct Printer<T> {
    value: T,
}

impl<T: width::Bitwidth> proof::Decree for Printer<T> {}
impl<T: width::Bitwidth> range::Clause for Printer<T> {
    const LOW: u64 = 1;
    const HIGH: u64 = Self::LIMIT as u64;
}

impl<T: width::Bitwidth> Printer<T> {
    pub const LIMIT: usize = if T::MINUS == 0 {
        T::MOST.ilog10() as usize + 1
    } else {
        T::MINUS.ilog10() as usize + 2
    };

    pub const fn new(value: T) -> Self {
        Self { value }
    }

    pub fn width(&self) -> range::Fitted<usize, Self> {
        use crate::proof::decimal::sealed::letters::letters;
        letters(self.value).fit()
    }

    pub(crate) fn padded<const N: usize>(self, target: &mut [u8; N]) {
        const { assert!(N >= Self::LIMIT) }
        self.emit(target);
    }

    /// the letters of a number below a thousand, and how many they are
    pub(crate) fn few(&self) -> Option<([u8; 4], u32)> {
        let bits = decimal::bits(self.value);
        if bits < 1000 && bits <= T::MOST {
            Some(decimal::Figures::lead(bits as u64))
        } else {
            None
        }
    }

    #[inline(always)]
    pub fn split(&self) -> Option<(bool, u64)> {
        if T::MOST > u64::MAX as u128 {
            return None;
        }
        let (sign, mass) = decimal::parts(self.value);
        Some((sign == decimal::Polarity::Subtract, mass as u64))
    }

    pub(crate) fn emit<B: Digit>(&self, mut digits: &mut [B]) {
        let (sign, mut mass) = decimal::parts(self.value);
        if let decimal::Polarity::Subtract = sign
            && let [first, rest @ ..] = digits
        {
            *first = B::digit(b'-');
            digits = rest;
        }
        let few = mass as u16;
        match digits.as_rchunks_mut::<2>() {
            ([one], []) => return *one = B::digit(b'0' | few as u8),
            ([], [low]) => return *low = pair(few),
            ([one], [low]) => {
                *one = B::digit(b'0' | (few / 100) as u8);
                return *low = pair(few % 100);
            }
            ([], [high, low]) => {
                *high = pair(few / 100);
                return *low = pair(few % 100);
            }
            _ => {}
        }
        let wide = T::MOST > u64::MAX as u128;
        let mut limbs = digits.rchunks_mut(if wide { 18 } else { usize::MAX });
        while let Some(limb) = limbs.next() {
            let mut word = if wide && limbs.len() != 0 {
                const LIMB: u128 = 1_000_000_000_000_000_000;
                let low = mass % LIMB;
                mass /= LIMB;
                low as u64
            } else {
                mass as u64
            };
            let (head, pairs) = limb.as_rchunks_mut::<2>();
            for pair in pairs.iter_mut().rev() {
                *pair = Printer::<u8>::PAIRS[(word % 100) as usize].map(B::digit);
                word /= 100;
            }
            if let [first] = head {
                *first = B::digit(b'0' + (word % 10) as u8);
            }
        }
    }
}

fn pair<B: Digit>(few: u16) -> [B; 2] {
    Printer::<u8>::PAIRS[usize::from(few.min(99))].map(B::digit)
}

pub(crate) trait Digit {
    fn digit(byte: u8) -> Self;
}

impl Digit for u8 {
    fn digit(byte: u8) -> Self {
        byte
    }
}

impl Digit for mem::MaybeUninit<u8> {
    fn digit(byte: u8) -> Self {
        Self::new(byte)
    }
}

impl Printer<u8> {
    pub const PAIRS: [[u8; 2]; 100] = {
        let mut pairs = [[0; 2]; 100];
        let mut slots = pairs.as_mut_slice();
        while let [slot, rest @ ..] = slots {
            let value = 99 - rest.len() as u8;
            *slot = [b'0' + value / 10, b'0' + value % 10];
            slots = rest;
        }
        pairs
    };

    pub const fn hex(byte: u8) -> [u8; 2] {
        const LETTER: u8 = b'a' - b'0' - 10;
        let [high, low] = [byte >> 4, byte & 15];
        [
            b'0' + high + ((high + 6) >> 4) * LETTER,
            b'0' + low + ((low + 6) >> 4) * LETTER,
        ]
    }
}

impl Printer<u32> {
    pub fn word<const N: usize>(value: range::Fitted<u32, range::Degree<N>>) -> (u64, u32) {
        const { assert!(N < 1_000_000) }
        let n = u64::from(value.get());
        if n < 1000 {
            let (text, count) = decimal::Figures::lead(n);
            return (u32::from_le_bytes(text).into(), count);
        }
        let (text, count) = decimal::Figures::lead(n / 1000);
        let [digits @ .., _] = decimal::Figures::group(n % 1000);
        let [a, b, c] = digits.map(u64::from);
        let low = a | b << 8 | c << 16;
        (
            u64::from(u32::from_le_bytes(text)) | low << (8 * count),
            count + 3,
        )
    }
}

const _: () = {
    use std::num::NonZeroU32;

    assert!(size_of::<Printer<u32>>() == 4);
    assert!(size_of::<Option<Printer<NonZeroU32>>>() == 4);
    assert!(size_of::<Option<Printer<u64>>>() == 16);
};
