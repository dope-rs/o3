//! Compact sets retaining their native index domain.

use std::{marker, num::NonZero};

use crate::depot::array;

mod sealed;
pub use sealed::slots::{Detached, Fresh, Registered, Slots, Vacant};

/// At most sixteen members, retaining the native domain through every operation.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Set<I: array::raw::BitIndex<N>, const N: usize> {
    bits: u16,
    index: marker::PhantomData<fn() -> I>,
}

impl<I: array::raw::BitIndex<N>, const N: usize> Set<I, N> {
    const VALID: () = assert!(N <= u16::BITS as usize);

    pub const EMPTY: Self = {
        let () = Self::VALID;
        Self {
            bits: 0,
            index: marker::PhantomData,
        }
    };

    pub fn insert(&mut self, index: I) {
        self.bits |= 1 << index.index();
    }

    pub fn remove(&mut self, index: I) {
        self.bits &= !(1 << index.index());
    }

    pub fn contains(self, index: I) -> bool {
        self.bits & (1 << index.index()) != 0
    }

    pub const fn union(mut self, other: Self) -> Self {
        self.bits |= other.bits;
        self
    }

    pub const fn intersect(mut self, other: Self) -> Self {
        self.bits &= other.bits;
        self
    }

    pub const fn without(mut self, other: Self) -> Self {
        self.bits &= !other.bits;
        self
    }

    pub const fn complement(mut self) -> Self {
        self.bits = !self.bits & ((1_u32 << N) - 1) as u16;
        self
    }

    pub const fn is_empty(self) -> bool {
        self.bits == 0
    }

    pub const fn len(self) -> array::Len<N> {
        array::Len(self.bits.count_ones())
    }

    pub(in crate::depot) fn split_first(mut self) -> Option<(I, Self, NonZero<u16>)> {
        let () = Self::VALID;
        let mask = NonZero::new(self.bits)?;
        let first = I::from_index(&array::Len::<N>(mask.lowest_one()).slot());
        self.bits &= mask.get() - 1;
        Some((first, self, mask))
    }

    pub fn first(self) -> Option<I> {
        Some(self.split_first()?.0)
    }

    pub fn pop_first(&mut self) -> Option<I> {
        let (first, rest, _) = self.split_first()?;
        *self = rest;
        Some(first)
    }
}
