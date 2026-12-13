use std::num::NonZero;

use crate::{alloc, depot::capacity::Error};

/// A count representable by every u32-indexed collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Count(u32);

impl Count {
    pub const EMPTY: Self = Self(0);
    pub const MAX: Self = Self(u32::MAX);

    #[must_use]
    pub const fn new(count: u32) -> Self {
        Self(count)
    }

    #[must_use]
    pub const fn get(self) -> usize {
        self.0 as usize
    }

    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    #[must_use]
    pub const fn nonzero(self) -> Option<NonZero<u32>> {
        NonZero::new(self.0)
    }

    pub const fn geometric(
        current: usize,
        required: usize,
        limit: usize,
        floor: NonZero<u32>,
    ) -> Option<NonZero<u32>> {
        if current >= required || required > limit || limit > Self::MAX.get() {
            return None;
        }
        let limit = limit as u32;
        let growth = match (required as u32).checked_next_power_of_two() {
            Some(target) => target,
            None => limit,
        };
        let target = if growth < floor.get() {
            floor.get()
        } else {
            growth
        };
        let target = if target > limit { limit } else { target };
        Some(NonZero::<u32>::MIN.saturating_add(target - 1))
    }

    /// Admits a count whose last represented index fits the supplied domain.
    pub(in crate::depot) const fn try_index<E: Copy>(
        count: usize,
        maximum: usize,
        error: E,
    ) -> Result<Self, E> {
        if count > u32::MAX as usize || (count != 0 && count - 1 > maximum) {
            return Err(error);
        }
        Ok(Self::new(count as u32))
    }

    pub(in crate::depot) const fn try_count<E: Copy>(count: usize, error: E) -> Result<Self, E> {
        Self::try_index(count, u32::MAX as usize, error)
    }

    pub fn try_nonzero(count: NonZero<usize>) -> Result<NonZero<u32>, Error> {
        Self::try_narrow(count, Error::new(count.get()))
    }

    pub(in crate::depot) fn try_narrow<E>(
        count: NonZero<usize>,
        error: E,
    ) -> Result<NonZero<u32>, E> {
        NonZero::<u32>::try_from(count).ok().ok_or(error)
    }
}

impl alloc::raw::Empty for Count {
    const EMPTY: Self = Self::EMPTY;
}

impl TryFrom<usize> for Count {
    type Error = Error;

    fn try_from(count: usize) -> Result<Self, Self::Error> {
        Self::try_count(count, Error::new(count))
    }
}

// SAFETY: every copy retains the same immutable represented count.
unsafe impl alloc::raw::Extent for Count {
    fn len(&self) -> usize {
        self.0 as usize
    }
}

// SAFETY: the represented count is exact and `0..count` yields every index once.
unsafe impl alloc::raw::TailExtent for Count {
    type Index = u32;
}
