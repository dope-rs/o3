use std::{mem, num::NonZero};

pub use domain::Domain;
pub use key::Key;
pub use sealed::count::Count;

use crate::alloc;
use crate::depot::array::{self, Len, bits};

mod domain;
mod key;
mod sealed;

pub(in crate::depot) const fn run_slots<const K: usize, const R: usize>() -> usize {
    K + K * R
}

/// A requested count outside the u32 index domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    requested: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Full;

/// Why a bounded collection could not reserve capacity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    Full,
    Allocation(alloc::Error),
}

impl Error {
    pub(crate) const fn new(count: usize) -> Self {
        Self { requested: count }
    }

    #[must_use]
    pub const fn requested(self) -> usize {
        self.requested
    }
}

const _: () = {
    assert!(mem::size_of::<Reason>() == 1);
    assert!(mem::size_of::<Full>() == 0);
    assert!(mem::align_of::<Full>() == 1);
    assert!(mem::size_of::<Option<Full>>() == 1);
};

/// A nonzero count bounded by `MAX` and the u32 index domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Limit<const MAX: usize>(NonZero<u32>);

impl<const MAX: usize> Limit<MAX> {
    pub const MAX: usize = if MAX > u32::MAX as usize {
        u32::MAX as usize
    } else {
        MAX
    };

    pub const fn new(value: usize) -> Option<Self> {
        if value == 0 || value > Self::MAX {
            return None;
        }
        Some(Self(NonZero::<u32>::MIN.saturating_add(value as u32 - 1)))
    }

    pub fn from_len(len: Len<MAX>) -> Option<Self> {
        NonZero::new(len.get() as u32).map(Self)
    }

    pub fn take_first<I: array::raw::BitIndex<MAX>>(
        set: bits::Set<I, MAX>,
    ) -> Option<(I, bits::Set<I, MAX>, Self)> {
        let (first, rest, mask) = set.split_first()?;
        Some((first, rest, Self(mask.count_ones())))
    }

    pub const fn fixed<const N: usize>() -> Self {
        const {
            assert!(N != 0 && N <= Self::MAX);
        }
        Self(NonZero::<u32>::MIN.saturating_add(N as u32 - 1))
    }

    pub const fn get(self) -> usize {
        self.0.get() as usize
    }

    pub const fn count(self) -> NonZero<u32> {
        self.0
    }
}

const _: () = {
    assert!(mem::size_of::<Limit<65536>>() == mem::size_of::<u32>());
    assert!(mem::size_of::<Option<Limit<65536>>>() == mem::size_of::<u32>());
};

/// The retained (owner, key) pair names a physical slot in that owner's immutable extent.
/// Initialization and membership are not implied.
pub enum Physical {}
