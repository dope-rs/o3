use std::{num::NonZero, ops::Range};

use crate::mem;

/// Bytes retained by one value.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct Bytes(usize);

impl Bytes {
    pub const ZERO: Self = Self(0);

    pub const fn new(bytes: usize) -> Self {
        Self(bytes)
    }

    pub const fn get(self) -> usize {
        self.0
    }
}

/// A compact footprint with a positive value count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Counted {
    bytes: u32,
    values: NonZero<u32>,
}

impl Counted {
    pub const fn new(bytes: u32, values: NonZero<u32>) -> Self {
        Self { bytes, values }
    }

    pub const fn values(self) -> NonZero<u32> {
        self.values
    }
}

// SAFETY: the single value is implicit and the byte count is unchanged.
unsafe impl mem::raw::Amount<2, usize> for Bytes {
    fn get(self) -> [usize; 2] {
        [1, self.0]
    }
}

// SAFETY: both counts widen exactly on the supported targets.
unsafe impl mem::raw::Amount<2, usize> for Counted {
    fn get(self) -> [usize; 2] {
        [self.values.get() as usize, self.bytes as usize]
    }
}

/// A data slot without retained values or bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Data;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Value<A = [usize; 2], const DATA: bool = true>(A);

/// A positive count on the value or byte axis.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Units<const BYTES: bool>(pub NonZero<usize>);

impl<A: mem::raw::Amount<2, usize>> Value<A> {
    /// The data slot and both components of its footprint.
    pub const fn new(amount: A) -> Self {
        Self(amount)
    }

    /// The retained footprint without its data slot.
    pub const fn saved(amount: A) -> Value<A, false> {
        Value(amount)
    }

    pub const fn retained(self) -> Value<A, false> {
        Self::saved(self.0)
    }
}

// SAFETY: only the data axis is nonzero.
unsafe impl mem::raw::Amount<3, usize> for Data {
    const AXES: Range<usize> = 0..1;

    fn get(self) -> [usize; 3] {
        [1, 0, 0]
    }
}

unsafe impl<A: mem::raw::Amount<2, usize>, const DATA: bool> mem::raw::Amount<3, usize>
    for Value<A, DATA>
{
    const AXES: Range<usize> = if DATA { 0..3 } else { 1..3 };

    fn get(self) -> [usize; 3] {
        let [values, bytes] = self.0.get();
        [usize::from(DATA), values, bytes]
    }
}

// SAFETY: BYTES selects the same sole component for projection and arithmetic.
unsafe impl<const BYTES: bool> mem::raw::Amount<3, usize> for Units<BYTES> {
    const AXES: Range<usize> = if BYTES { 2..3 } else { 1..2 };

    fn get(self) -> [usize; 3] {
        let n = self.0.get();
        if BYTES { [0, 0, n] } else { [0, n, 0] }
    }
}

const _: () = {
    assert!(usize::BITS >= u32::BITS);
    assert!(size_of::<Data>() == 0);
    assert!(size_of::<Value>() == 2 * size_of::<usize>());
    assert!(size_of::<Value<Bytes, false>>() == size_of::<usize>());
    assert!(size_of::<Option<Value<Counted>>>() == 2 * size_of::<u32>());
    assert!(size_of::<Option<Units<false>>>() == size_of::<usize>());
    assert!(size_of::<Option<Units<true>>>() == size_of::<usize>());
};
