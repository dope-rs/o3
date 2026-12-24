use crate::proof::{decimal, outcome, range, width};
use std::convert;

pub trait Cause: Sized {
    const REJECT: Result<(), Self>;
}

impl Cause for () {
    const REJECT: Result<(), Self> = Err(());
}
impl Cause for convert::Infallible {
    const REJECT: Result<(), Self> = Ok(());
}

#[derive(Clone, Copy, Debug)]
pub(in crate::proof::decimal) enum Lead<S: decimal::Sigils> {
    Plain,
    Plus(S::Positum),
    Minus(S::Negated),
}

impl<S: decimal::Sigils> Lead<S> {
    pub(in crate::proof::decimal) fn read<T: width::Bitwidth>(byte: u8) -> Option<Self> {
        match (byte, S::Negated::REJECT, S::Positum::REJECT) {
            (b'-', Err(mark), _) if T::MINUS != 0 => Some(Self::Minus(mark)),
            (b'+', _, Err(mark)) => Some(Self::Plus(mark)),
            _ => None,
        }
    }
}

pub trait Negative<N> {
    fn negative(mark: N) -> Self;
}

impl Negative<convert::Infallible> for () {
    fn negative(mark: convert::Infallible) -> Self {
        match mark {}
    }
}
impl Negative<()> for decimal::Polarity {
    fn negative(_: ()) -> Self {
        Self::Subtract
    }
}

pub trait Enough: Sized {
    fn complete<M: width::Tallying>(value: M, digits: usize, most: usize) -> Result<M, Self>;
}

impl Enough for outcome::Dry {
    fn complete<M: width::Tallying>(value: M, digits: usize, _: usize) -> Result<M, Self> {
        if digits == 0 { Err(Self) } else { Ok(value) }
    }
}
impl Enough for convert::Infallible {
    fn complete<M: width::Tallying>(value: M, digits: usize, most: usize) -> Result<M, Self> {
        Ok(M::low(value.widen() * 10u128.pow((most - digits) as u32)))
    }
}
impl<const N: usize> Enough for outcome::Clipped<range::Fitted<usize, range::Degree<N>>> {
    fn complete<M: width::Tallying>(value: M, digits: usize, _: usize) -> Result<M, Self> {
        range::Degree::<N>::short(digits)?;
        Ok(value)
    }
}

pub trait Tail<'a, R>: Sized {
    const END: R;
    fn stop(byte: u8, rest: &'a [u8]) -> Result<R, Self>;
}

impl<'a> Tail<'a, ()> for u8 {
    const END: () = ();
    fn stop(byte: u8, _: &'a [u8]) -> Result<(), Self> {
        Err(byte)
    }
}
impl<'a> Tail<'a, &'a [u8]> for convert::Infallible {
    const END: &'a [u8] = &[];
    fn stop(_: u8, rest: &'a [u8]) -> Result<&'a [u8], Self> {
        Ok(rest)
    }
}
