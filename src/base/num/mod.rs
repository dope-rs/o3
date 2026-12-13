use std::{mem, num::NonZero};

use crate::base::marker::ThreadBound;

pub mod bounded;
pub mod raw;
pub(crate) mod sealed;

/// A closed non-wrapping logical generation; `None` permanently exhausts identity.
/// Issuance and comparison cannot invoke caller-provided code.
pub trait Step: Copy + Eq + sealed::Sealed {
    const INITIAL: Self;

    #[must_use]
    fn next(self) -> Option<Self>;
}

/// A non-wrapping nonzero identity confined to its constructing thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Epoch<const MAX: u64 = { u64::MAX }>(NonZero<u64>, ThreadBound);

impl Epoch {
    pub const INITIAL: Self = Self(NonZero::<u64>::MIN, ThreadBound::NEW);

    pub const fn new(value: NonZero<u64>, thread: ThreadBound) -> Self {
        Self(value, thread)
    }
}

impl<const MAX: u64> Epoch<MAX> {
    pub const fn get(self) -> NonZero<u64> {
        self.0
    }

    pub const fn into_parts(self) -> (NonZero<u64>, ThreadBound) {
        (self.0, self.1)
    }

    #[must_use]
    pub const fn checked_add(self, value: u64) -> Option<Self> {
        match self.0.checked_add(value) {
            Some(next) if next.get() <= MAX => Some(Self(next, self.1)),
            Some(_) | None => None,
        }
    }
}

impl<const MAX: u64> sealed::Sealed for Epoch<MAX> {}

impl<const MAX: u64> Step for Epoch<MAX> {
    const INITIAL: Self = {
        assert!(MAX >= 1);
        Self(NonZero::<u64>::MIN, ThreadBound::NEW)
    };

    fn next(self) -> Option<Self> {
        self.checked_add(1)
    }
}

/// Monotonic generation bounded by `MAX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Generation<const MAX: u32 = { u32::MAX }>(u32);

impl<const MAX: u32> Generation<MAX> {
    pub const INITIAL: Self = Self(0);

    pub const fn get(self) -> u32 {
        self.0
    }
}

impl<const MAX: u32> sealed::Sealed for Generation<MAX> {}

impl<const MAX: u32> Step for Generation<MAX> {
    const INITIAL: Self = Self::INITIAL;

    fn next(self) -> Option<Self> {
        if self.0 < MAX {
            Some(Self(self.0 + 1))
        } else {
            None
        }
    }
}

impl Generation {
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
}

const _: () = {
    assert!(mem::size_of::<Epoch>() == mem::size_of::<u64>());
    assert!(mem::size_of::<Option<Epoch>>() == mem::size_of::<u64>());
    assert!(mem::size_of::<Generation>() == mem::size_of::<u32>());
    assert!(mem::align_of::<Generation>() == mem::align_of::<u32>());
};
