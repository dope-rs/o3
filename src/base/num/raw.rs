use std::{fmt::Debug, num::NonZero};

use crate::base::num::sealed;

pub trait Word: Copy + Eq + sealed::Sealed {
    const ZERO: Self;
    const MAX: NonZero<usize>;
    fn offset(self) -> usize;
    /// # Safety
    /// The offset is at most this word’s inclusive maximum.
    unsafe fn from_offset(offset: usize) -> Self;
}

pub trait Width: Word {
    type Positive: Copy + Eq + Debug + TryFrom<Self>;

    fn from_usize(value: usize) -> Self;
}

impl Width for u8 {
    type Positive = NonZero<Self>;

    fn from_usize(value: usize) -> Self {
        value as Self
    }
}

impl Width for u16 {
    type Positive = NonZero<Self>;

    fn from_usize(value: usize) -> Self {
        value as Self
    }
}

impl Width for u32 {
    type Positive = NonZero<Self>;

    fn from_usize(value: usize) -> Self {
        value as Self
    }
}

impl Width for usize {
    type Positive = NonZero<Self>;

    fn from_usize(value: usize) -> Self {
        value
    }
}

impl Word for u8 {
    const ZERO: Self = 0;
    const MAX: NonZero<usize> = NonZero::<usize>::MIN.saturating_add(u8::MAX as usize - 1);

    fn offset(self) -> usize {
        self as usize
    }

    unsafe fn from_offset(offset: usize) -> Self {
        Self::from_usize(offset)
    }
}

impl Word for u16 {
    const ZERO: Self = 0;
    const MAX: NonZero<usize> = NonZero::<usize>::MIN.saturating_add(u16::MAX as usize - 1);

    fn offset(self) -> usize {
        self as usize
    }

    unsafe fn from_offset(offset: usize) -> Self {
        Self::from_usize(offset)
    }
}

impl Word for u32 {
    const ZERO: Self = 0;
    const MAX: NonZero<usize> = NonZero::<usize>::MIN.saturating_add(u32::MAX as usize - 1);

    fn offset(self) -> usize {
        self as usize
    }

    unsafe fn from_offset(offset: usize) -> Self {
        Self::from_usize(offset)
    }
}

impl Word for usize {
    const ZERO: Self = 0;
    const MAX: NonZero<usize> = NonZero::<usize>::MAX;

    fn offset(self) -> usize {
        self
    }

    unsafe fn from_offset(offset: usize) -> Self {
        Self::from_usize(offset)
    }
}
