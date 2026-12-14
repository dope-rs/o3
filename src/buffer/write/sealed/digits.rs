use std::{borrow::BorrowMut, num::NonZero};

use crate::{
    base::num::bounded,
    buffer::{
        self,
        write::{self, consume},
    },
};

pub struct Digits<const SHORT: bool = false, const PAD: bool = false> {
    value: u64,
    width: NonZero<usize>,
}

impl Digits {
    pub const PAIRS: [[u8; 2]; 100] = {
        let mut pairs = [[0; 2]; 100];
        let mut i = 0;
        while i < pairs.len() {
            pairs[i] = [b'0' + (i / 10) as u8, b'0' + (i % 10) as u8];
            i += 1;
        }
        pairs
    };

    pub fn pair<const MIN: u32, const MAX: u32>(
        value: bounded::raw::NonZeroU32<MIN, MAX>,
        pairs: &[[u8; 2]; 100],
    ) -> &[u8; 2] {
        const { assert!(MAX < 100) };
        unsafe { pairs.get_unchecked(value.into_usize()) }
    }

    pub fn new(value: u64) -> Self {
        Self {
            value,
            width: NonZero::<usize>::MIN
                .saturating_add((NonZero::<u64>::MIN | value).ilog10() as usize),
        }
    }

    pub fn tabled(value: u64) -> Self {
        const POWERS: [u64; 20] = {
            let mut powers = [1; 20];
            let mut i = 1;
            while i < powers.len() {
                powers[i] = powers[i - 1] * 10;
                i += 1;
            }
            powers
        };
        let least = value | 1;
        let floor = (((u64::BITS - least.leading_zeros()) * 1233) >> 12) as usize;
        Self {
            value,
            width: NonZero::<usize>::MIN.saturating_add(floor - usize::from(least < POWERS[floor])),
        }
    }

    pub fn from_bounded<const MIN: u32, const MAX: u32>(
        value: bounded::raw::U32<MIN, MAX>,
    ) -> Self {
        let value = value.get();
        if const { MAX >= 1_000_000 } {
            return Self::new(u64::from(value));
        }
        let extra = usize::from(MIN >= 10 || (MAX >= 10 && value >= 10))
            + usize::from(MIN >= 100 || (MAX >= 100 && value >= 100))
            + usize::from(MIN >= 1_000 || (MAX >= 1_000 && value >= 1_000))
            + usize::from(MIN >= 10_000 || (MAX >= 10_000 && value >= 10_000))
            + usize::from(MIN >= 100_000 || (MAX >= 100_000 && value >= 100_000));
        Self {
            value: u64::from(value),
            width: NonZero::<usize>::MIN.saturating_add(extra),
        }
    }

    pub const fn padded(value: usize) -> Digits<false, true> {
        Digits {
            value: value as u64,
            width: NonZero::<usize>::MIN.saturating_add(19),
        }
    }

    pub const fn write_len(value: usize, out: &mut [u8; 20]) -> &[u8] {
        unsafe { suffix(value as u64, out, usize::BITS <= 32) }
    }

    pub const fn write_u32(value: u32, out: &mut [u8; 10]) -> &[u8] {
        unsafe { suffix(value as u64, out, true) }
    }
}

impl Digits<true> {
    pub fn short(value: bounded::raw::U32<0, 99>) -> Self {
        let Digits { value, width } = Digits::from_bounded(value);
        Self { value, width }
    }
}

impl<const SHORT: bool, const PAD: bool> Digits<SHORT, PAD> {
    pub const fn width(&self) -> NonZero<usize> {
        self.width
    }

    pub fn try_frame<const A: usize, const B: usize>(
        &self,
        out: &mut write::raw::Slice<'_, impl BorrowMut<usize>>,
        before: [&[u8]; A],
        after: [&[u8]; B],
        tail: impl buffer::raw::Initializer,
    ) -> Result<(), consume::Error> {
        use buffer::raw::Transfer as _;
        use write::raw::Writer as _;

        let (len, spare) = out.parts();
        let start = extent(&before);
        let end = start.saturating_add(self.width.get());
        let head = end.saturating_add(extent(&after));
        let added = head.saturating_add(tail.len());
        consume::Error::check(added, spare.len())?;
        let base = spare.as_mut_ptr().cast::<u8>();
        unsafe {
            before.copy_to(base);
            self.emit(base.add(start));
            after.copy_to(base.add(end));
            tail.initialize(write::Output::from_mut(
                spare.get_unchecked_mut(head..added),
            ));
        }
        *len += added;
        Ok(())
    }

    unsafe fn emit(&self, out: *mut u8) {
        let narrow = PAD && usize::BITS <= 32;
        let start = unsafe { reverse::<SHORT>(self.value, out, self.width.get(), narrow) };
        if PAD {
            unsafe { out.write_bytes(b'0', start) };
        }
    }
}

unsafe impl<const SHORT: bool, const PAD: bool> buffer::raw::Initializer for &Digits<SHORT, PAD> {
    fn len(&self) -> usize {
        self.width.get()
    }

    unsafe fn initialize(self, target: &mut write::Output) {
        unsafe { self.emit(target.as_mut_ptr()) };
    }
}

fn extent<const N: usize>(parts: &[&[u8]; N]) -> usize {
    parts
        .iter()
        .copied()
        .map(<[u8]>::len)
        .fold(0, usize::saturating_add)
}

const unsafe fn suffix(value: u64, out: &mut [u8], narrow: bool) -> &[u8] {
    let start = unsafe { reverse::<false>(value, out.as_mut_ptr(), out.len(), narrow) };
    unsafe { out.split_at_unchecked(start).1 }
}

const unsafe fn reverse<const SHORT: bool>(
    mut value: u64,
    out: *mut u8,
    mut start: usize,
    narrow: bool,
) -> usize {
    while !SHORT && value >= 100 {
        let (rem, next) = if narrow {
            let word = value as u32;
            ((word % 100) as usize, (word / 100) as u64)
        } else {
            ((value % 100) as usize, value / 100)
        };
        start -= 2;
        unsafe { store(out.add(start), rem) };
        value = next;
    }
    let single = if SHORT { start == 1 } else { value < 10 };
    if single {
        start -= 1;
        unsafe { out.add(start).write(b'0' + value as u8) };
    } else {
        start -= 2;
        unsafe { store(out.add(start), value as usize) };
    }
    start
}

const unsafe fn store(out: *mut u8, value: usize) {
    unsafe {
        out.cast::<[u8; 2]>()
            .write(*Digits::PAIRS.as_ptr().add(value))
    };
}

const _: () = assert!(usize::BITS <= u64::BITS);
