use crate::proof::decimal;
use std::{convert, fmt, num};

mod tallying;
pub(crate) use tallying::Tallying;

/// an integer of std: signed, unsigned or never zero
pub trait Bitwidth:
    Copy + Ord + Into<Self::Naked> + TryFrom<Self::Naked, Error = Self::Failure>
{
    type Failure: decimal::Reject<Word<Self::Naked> = Self>;
    type Naked: Bitwidth + TryInto<u128> + decimal::Numeral<Self::Mass>;
    type Mass: Tallying + Given<0> + fmt::Debug;
    type Ordinate: Bitwidth<Naked = Self::Naked, Mass = Self::Mass, Ordinate = Self::Ordinate>;
    const LEAST: u128 = <Self::Failure as decimal::Reject>::LEAST;
    const MOST: u128 = Self::Naked::MOST;
    const MINUS: u128 = Self::Naked::MINUS;
}

impl Bitwidth for u8 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = Self;
    type Ordinate = num::NonZeroU8;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = 0;
}
impl Bitwidth for u16 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = Self;
    type Ordinate = num::NonZeroU16;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = 0;
}
impl Bitwidth for u32 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = Self;
    type Ordinate = num::NonZeroU32;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = 0;
}
impl Bitwidth for u64 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = Self;
    type Ordinate = num::NonZeroU64;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = 0;
}
impl Bitwidth for u128 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = Self;
    type Ordinate = num::NonZeroU128;
    const MOST: u128 = Self::MAX;
    const MINUS: u128 = 0;
}
impl Bitwidth for usize {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = Self;
    type Ordinate = num::NonZeroUsize;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = 0;
}

impl Bitwidth for i8 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = u8;
    type Ordinate = num::NonZeroI8;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = Self::MIN.unsigned_abs() as u128;
}
impl Bitwidth for i16 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = u16;
    type Ordinate = num::NonZeroI16;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = Self::MIN.unsigned_abs() as u128;
}
impl Bitwidth for i32 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = u32;
    type Ordinate = num::NonZeroI32;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = Self::MIN.unsigned_abs() as u128;
}
impl Bitwidth for i64 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = u64;
    type Ordinate = num::NonZeroI64;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = Self::MIN.unsigned_abs() as u128;
}
impl Bitwidth for i128 {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = u128;
    type Ordinate = num::NonZeroI128;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = Self::MIN.unsigned_abs();
}
impl Bitwidth for isize {
    type Failure = convert::Infallible;
    type Naked = Self;
    type Mass = usize;
    type Ordinate = num::NonZeroIsize;
    const MOST: u128 = Self::MAX as u128;
    const MINUS: u128 = Self::MIN.unsigned_abs() as u128;
}

impl Bitwidth for num::NonZeroU8 {
    type Failure = num::TryFromIntError;
    type Naked = u8;
    type Mass = u8;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroU16 {
    type Failure = num::TryFromIntError;
    type Naked = u16;
    type Mass = u16;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroU32 {
    type Failure = num::TryFromIntError;
    type Naked = u32;
    type Mass = u32;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroU64 {
    type Failure = num::TryFromIntError;
    type Naked = u64;
    type Mass = u64;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroU128 {
    type Failure = num::TryFromIntError;
    type Naked = u128;
    type Mass = u128;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroUsize {
    type Failure = num::TryFromIntError;
    type Naked = usize;
    type Mass = usize;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroI8 {
    type Failure = num::TryFromIntError;
    type Naked = i8;
    type Mass = u8;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroI16 {
    type Failure = num::TryFromIntError;
    type Naked = i16;
    type Mass = u16;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroI32 {
    type Failure = num::TryFromIntError;
    type Naked = i32;
    type Mass = u32;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroI64 {
    type Failure = num::TryFromIntError;
    type Naked = i64;
    type Mass = u64;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroI128 {
    type Failure = num::TryFromIntError;
    type Naked = i128;
    type Mass = u128;
    type Ordinate = Self;
}
impl Bitwidth for num::NonZeroIsize {
    type Failure = num::TryFromIntError;
    type Naked = isize;
    type Mass = usize;
    type Ordinate = Self;
}

/// the constant `N` as this integer
pub trait Given<const N: u64>: Bitwidth {
    const GIVEN: Self;
}

impl<const N: u64> Given<N> for u8 {
    const GIVEN: Self = {
        assert!(N <= Self::MAX as u64);
        N as Self
    };
}
impl<const N: u64> Given<N> for u16 {
    const GIVEN: Self = {
        assert!(N <= Self::MAX as u64);
        N as Self
    };
}
impl<const N: u64> Given<N> for u32 {
    const GIVEN: Self = {
        assert!(N <= Self::MAX as u64);
        N as Self
    };
}
impl<const N: u64> Given<N> for u64 {
    const GIVEN: Self = N;
}
impl<const N: u64> Given<N> for u128 {
    const GIVEN: Self = N as Self;
}
impl<const N: u64> Given<N> for usize {
    const GIVEN: Self = {
        assert!(N <= Self::MAX as u64);
        N as Self
    };
}
impl<const N: u64> Given<N> for i8 {
    const GIVEN: Self = {
        assert!(N <= Self::MAX as u64);
        N as Self
    };
}
impl<const N: u64> Given<N> for i16 {
    const GIVEN: Self = {
        assert!(N <= Self::MAX as u64);
        N as Self
    };
}
impl<const N: u64> Given<N> for i32 {
    const GIVEN: Self = {
        assert!(N <= Self::MAX as u64);
        N as Self
    };
}
impl<const N: u64> Given<N> for isize {
    const GIVEN: Self = {
        assert!(N <= Self::MAX as u64);
        N as Self
    };
}
impl<const N: u64> Given<N> for i64 {
    const GIVEN: Self = {
        assert!(N <= Self::MAX as u64);
        N as Self
    };
}

impl<const N: u64> Given<N> for num::NonZeroU8 {
    const GIVEN: Self = Self::MIN.saturating_add(<u8 as Given<N>>::GIVEN - 1);
}
impl<const N: u64> Given<N> for num::NonZeroU16 {
    const GIVEN: Self = Self::MIN.saturating_add(<u16 as Given<N>>::GIVEN - 1);
}
impl<const N: u64> Given<N> for num::NonZeroU32 {
    const GIVEN: Self = Self::MIN.saturating_add(<u32 as Given<N>>::GIVEN - 1);
}
impl<const N: u64> Given<N> for num::NonZeroU64 {
    const GIVEN: Self = Self::MIN.saturating_add(N - 1);
}
impl<const N: u64> Given<N> for num::NonZeroU128 {
    const GIVEN: Self = Self::MIN.saturating_add(<u128 as Given<N>>::GIVEN - 1);
}
impl<const N: u64> Given<N> for num::NonZeroUsize {
    const GIVEN: Self = Self::MIN.saturating_add(<usize as Given<N>>::GIVEN - 1);
}
