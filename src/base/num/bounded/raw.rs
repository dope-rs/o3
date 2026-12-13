use std::num::NonZero;

use crate::base::num::bounded;

/// A `u32` proven to lie in the inclusive `MIN..=MAX` bounds.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct U32<const MIN: u32, const MAX: u32>(pub(super) u32);

impl<const MIN: u32, const MAX: u32> U32<MIN, MAX> {
    /// # Safety
    /// `value` satisfies the inclusive `MIN..=MAX` bounds.
    pub const unsafe fn from_proven(value: u32) -> Self {
        Self(value)
    }

    pub const fn new(value: u32) -> Option<Self> {
        Self::from_usize(value as usize)
    }

    /// Constructs the bound from a compile-time value within its range.
    pub const fn exact<const VALUE: u32>() -> Self {
        const { assert!(MIN <= VALUE && VALUE <= MAX, "bounds") };
        Self(VALUE)
    }

    pub const fn from_usize(value: usize) -> Option<Self> {
        if bounded::contains(value, MIN as usize, MAX as usize) {
            Some(Self(value as u32))
        } else {
            None
        }
    }

    /// Clamps to the inclusive bounds.
    pub const fn clamp(value: usize) -> Self {
        const { assert!(MIN <= MAX, "bounded U32 clamp requires MIN <= MAX") };
        Self(bounded::clamp(value, MIN as usize, MAX as usize) as u32)
    }

    pub const fn get(self) -> u32 {
        self.0
    }

    /// Retains the range of the difference between two admitted values.
    pub const fn abs_diff(self, other: Self) -> U32<0, MAX> {
        U32(self.0.abs_diff(other.0))
    }

    pub const fn checked_sub(self, other: Self) -> Option<U32<0, MAX>> {
        match self.0.checked_sub(other.0) {
            Some(value) => Some(U32(value)),
            None => None,
        }
    }

    pub const fn into_usize(self) -> usize {
        self.get() as usize
    }

    /// Widens the retained range without checking its value again.
    pub const fn widen<const LOW: u32, const HIGH: u32>(self) -> U32<LOW, HIGH> {
        const { assert!(LOW <= MIN && MAX <= HIGH, "widen") };
        U32(self.0)
    }
}

impl<const MAX: u32> U32<0, MAX> {
    pub const fn nonzero(self) -> Option<NonZeroU32<1, MAX>> {
        match NonZero::new(self.0) {
            Some(value) => Some(NonZeroU32(value)),
            None => None,
        }
    }

    pub const fn mask(bits: u32) -> Self {
        Self(bits & MAX)
    }

    pub const fn position<const END: u32>(self) -> NonZeroU32<1, END> {
        const { assert!(MAX < END, "bounds") };
        NonZeroU32(NonZero::<u32>::MIN.saturating_add(self.get()))
    }

    /// Selects a count no greater than the retained limit.
    pub const fn prefix(value: usize, limit: Self) -> Self {
        Self(bounded::prefix(value, limit.0 as usize) as u32)
    }

    pub const fn try_usize(value: usize) -> Result<Self, bounded::Overflow<MAX>> {
        match NonZero::<usize>::new(value.saturating_sub(MAX as usize)) {
            Some(excess) => Err(bounded::Overflow::new(excess)),
            None => Ok(Self(value as u32)),
        }
    }
}

/// A `u32` proven to lie in the inclusive `MIN..=MAX` range of a nonzero value.
///
/// The field is nonzero, so `Option` keeps the niche that a plain bounded value
/// loses: `Option<NonZeroU32<MIN, MAX>>` stays one word wide.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NonZeroU32<const MIN: u32, const MAX: u32>(pub(super) NonZero<u32>);

impl<const MIN: u32, const MAX: u32> NonZeroU32<MIN, MAX> {
    /// # Safety
    /// `MIN..=MAX` is a nonempty nonzero range containing `value`.
    pub const unsafe fn from_proven(value: NonZero<u32>) -> Self {
        let () = Self::RANGE;
        Self(value)
    }

    const RANGE: () = bounded::nonzero(MIN as usize, MAX as usize);

    pub const fn new(value: u32) -> Option<Self> {
        Self::from_usize(value as usize)
    }

    /// Constructs the bound from a compile-time value within its range.
    pub const fn exact<const VALUE: u32>() -> Self {
        const { assert!(1 <= MIN && MIN <= VALUE && VALUE <= MAX, "nonzero bounds") };
        Self(NonZero::<u32>::MIN.saturating_add(VALUE - 1))
    }

    pub const fn fixed<const VALUE: usize>() -> Self {
        const {
            assert!(
                1 <= MIN && MIN as usize <= VALUE && VALUE <= MAX as usize,
                "nonzero bounds"
            )
        };
        Self(NonZero::<u32>::MIN.saturating_add(VALUE as u32 - 1))
    }

    pub const fn from_u16(value: NonZero<u16>) -> Self {
        const { assert!(MIN == 1 && u16::MAX as u32 <= MAX, "nonzero bounds") };
        Self(NonZero::<u32>::MIN.saturating_add(value.get() as u32 - 1))
    }

    pub const fn from_usize(value: usize) -> Option<Self> {
        let () = Self::RANGE;
        match NonZero::new(value as u32) {
            Some(n) if bounded::contains(value, MIN as usize, MAX as usize) => Some(Self(n)),
            _ => None,
        }
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }

    pub const fn nonzero(self) -> NonZero<u32> {
        self.0
    }

    /// Widens this bound to the same range without a plain bounded value.
    pub const fn into_u32(self) -> U32<MIN, MAX> {
        U32(self.get())
    }

    /// Converts a one-based position without rechecking its retained range.
    pub const fn into_index<const END: u32>(self) -> U32<0, END> {
        const { assert!(MAX != 0 && MAX - 1 <= END, "bounds") };
        U32(self.get() - 1)
    }

    pub const fn into_usize(self) -> usize {
        self.get() as usize
    }
}

impl<const MAX: u32> NonZeroU32<1, MAX> {
    pub const fn try_usize(value: NonZero<usize>) -> Result<Self, bounded::Overflow<MAX>> {
        match U32::<0, MAX>::try_usize(value.get()) {
            Ok(count) => Ok(Self(NonZero::<u32>::MIN.saturating_add(count.get() - 1))),
            Err(error) => Err(error),
        }
    }

    pub const fn extend<const ADD: u32, const END: u32>(self) -> NonZeroU32<1, END> {
        const { assert!(MAX as u64 + ADD as u64 <= END as u64, "bounds") };
        NonZeroU32(self.0.saturating_add(ADD))
    }
}

impl U32<0, { u32::MAX - 1 }> {
    /// Converts a nonzero one-based position to its zero-based index.
    pub const fn from_one(position: NonZero<u32>) -> Self {
        Self(position.get() - 1)
    }
}
