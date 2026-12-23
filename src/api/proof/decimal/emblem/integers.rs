use crate::proof::{decimal, outcome, width};
use std::{convert, fmt, num};

pub trait Reject: Sized + fmt::Debug {
    type Word<N: width::Bitwidth>;
    type Cause: Copy + fmt::Debug;
    const LEAST: u128;
    fn reject(self) -> (Self::Cause, outcome::Dry);
}

impl Reject for convert::Infallible {
    type Word<N: width::Bitwidth> = N;
    type Cause = Self;
    const LEAST: u128 = 0;
    fn reject(self) -> (Self, outcome::Dry) {
        match self {}
    }
}

impl Reject for num::TryFromIntError {
    type Word<N: width::Bitwidth> = N::Ordinate;
    type Cause = ();
    const LEAST: u128 = 1;
    fn reject(self) -> ((), outcome::Dry) {
        ((), outcome::Dry)
    }
}

pub trait Numeral<M>: Sized {
    fn bits(self) -> M;
    fn integer(bits: M) -> Self;
}

impl<M: width::Tallying> Numeral<M> for M {
    fn bits(self) -> M {
        self
    }
    fn integer(bits: M) -> Self {
        bits
    }
}

impl Numeral<u8> for i8 {
    fn bits(self) -> u8 {
        self.cast_unsigned()
    }
    fn integer(bits: u8) -> Self {
        bits.cast_signed()
    }
}

impl Numeral<u16> for i16 {
    fn bits(self) -> u16 {
        self.cast_unsigned()
    }
    fn integer(bits: u16) -> Self {
        bits.cast_signed()
    }
}

impl Numeral<u32> for i32 {
    fn bits(self) -> u32 {
        self.cast_unsigned()
    }
    fn integer(bits: u32) -> Self {
        bits.cast_signed()
    }
}

impl Numeral<u64> for i64 {
    fn bits(self) -> u64 {
        self.cast_unsigned()
    }
    fn integer(bits: u64) -> Self {
        bits.cast_signed()
    }
}

impl Numeral<u128> for i128 {
    fn bits(self) -> u128 {
        self.cast_unsigned()
    }
    fn integer(bits: u128) -> Self {
        bits.cast_signed()
    }
}

impl Numeral<usize> for isize {
    fn bits(self) -> usize {
        self.cast_unsigned()
    }
    fn integer(bits: usize) -> Self {
        bits.cast_signed()
    }
}

pub(in crate::proof::decimal) fn signed<M: width::Tallying>(
    value: M,
    sign: decimal::Polarity,
) -> M {
    match sign {
        decimal::Polarity::Additive => value,
        decimal::Polarity::Subtract => M::low(value.widen().wrapping_neg()),
    }
}
