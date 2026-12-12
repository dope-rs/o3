use std::{marker, num::NonZero};

/// A row count derived without erasing its admitted root count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Rows<C: crate::depot::raw::Count, const N: usize>(C);

impl<C: crate::depot::raw::Count, const N: usize> Rows<C, N> {
    pub const fn new(count: C) -> Self {
        const {
            let _ = <Self as crate::depot::raw::Count>::MAX;
        }
        Self(count)
    }

    pub(in crate::depot) const fn root(self) -> C {
        self.0
    }
}

/// The original power-of-two bucket count, retaining its static root bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Buckets<C: crate::depot::raw::Count, const MULTIPLIER: usize> {
    count: NonZero<u32>,
    root: marker::PhantomData<C>,
}

impl<C: crate::depot::raw::Count, const MULTIPLIER: usize> Buckets<C, MULTIPLIER> {
    pub fn new(root: C) -> Self {
        const {
            assert!(C::MIN != 0);
            let _ = <Self as crate::depot::raw::Count>::MAX;
        }
        let count = (root.count().raw() as u64 * MULTIPLIER as u64).next_power_of_two() as u32;
        Self {
            count: NonZero::<u32>::MIN.saturating_add(count - 1),
            root: marker::PhantomData,
        }
    }

    pub(in crate::depot) const fn get(self) -> NonZero<u32> {
        self.count
    }
}
