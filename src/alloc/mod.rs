use std::mem;

pub use error::Error;
pub use gap::Gap;

use crate::alloc;

pub mod array;
mod error;
mod gap;
pub mod raw;
pub mod tail;

/// The allocator could not satisfy a validated layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exhausted;

/// Capacity or layout arithmetic exceeded a representable bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overflow;

/// Fallible allocation for one boxed value.
pub trait BoxExt<T>: Sized {
    fn try_new(value: T) -> Result<Self, Exhausted>;
}

impl<T> BoxExt<T> for Box<T> {
    fn try_new(value: T) -> Result<Self, Exhausted> {
        Ok(Box::write(array::raw::try_uninit()?, value))
    }
}

/// Fallible allocation for an uninitialized boxed array of exact length.
pub trait BoxArrayExt<T, const N: usize>: Sized {
    fn try_uninit() -> Result<Box<[mem::MaybeUninit<T>; N]>, Exhausted>;

    fn try_repeat(value: T) -> Result<Self, Exhausted>
    where
        T: Copy;
}

impl<T, const N: usize> BoxArrayExt<T, N> for Box<[T; N]> {
    fn try_uninit() -> Result<Box<[mem::MaybeUninit<T>; N]>, Exhausted> {
        array::raw::try_fixed()
    }

    fn try_repeat(value: T) -> Result<Self, Exhausted>
    where
        T: Copy,
    {
        array::raw::try_repeat(value)
    }
}

/// Fallible allocation and initialization for one boxed slice.
pub trait BoxSliceExt<T>: Sized {
    fn try_uninit(len: usize) -> Result<Box<[mem::MaybeUninit<T>]>, Error>;

    fn try_copy(source: &[T]) -> Result<Self, Exhausted>
    where
        T: Copy;

    fn try_repeat(len: usize, value: T) -> Result<Self, Error>
    where
        T: Copy;

    /// Allocates first, then constructs each default value.
    fn try_default(len: usize) -> Result<Self, Error>
    where
        T: Default;

    /// Allocates first, then calls the generator once per element.
    fn try_init(len: usize, init: impl FnMut() -> T) -> Result<Self, Error>;

    /// Allocates first, then initializes each index in ascending order.
    fn try_from_fn(len: usize, init: impl FnMut(usize) -> T) -> Result<Self, Error>;
}

impl<T> BoxSliceExt<T> for Box<[T]> {
    fn try_uninit(len: usize) -> Result<Box<[mem::MaybeUninit<T>]>, Error> {
        array::raw::Block::try_new(len, ()).map(array::raw::boxed)
    }

    fn try_copy(source: &[T]) -> Result<Self, Exhausted>
    where
        T: Copy,
    {
        array::raw::try_copy(source).map(array::raw::boxed)
    }

    fn try_repeat(len: usize, value: T) -> Result<Self, Error>
    where
        T: Copy,
    {
        Self::try_init(len, || value)
    }

    fn try_default(len: usize) -> Result<Self, Error>
    where
        T: Default,
    {
        Self::try_init(len, T::default)
    }

    fn try_init(len: usize, init: impl FnMut() -> T) -> Result<Self, Error> {
        let block = array::raw::Block::try_new(len, ())?;
        Ok(array::raw::boxed(block.repeat_with(init)))
    }

    fn try_from_fn(len: usize, init: impl FnMut(usize) -> T) -> Result<Self, Error> {
        let block = array::raw::Block::try_new(len, ())?;
        Ok(array::raw::boxed(block.init(init)))
    }
}

/// Fallible allocation and reservation for a vector.
pub trait VecExt<T>: Sized {
    fn try_new(cap: usize) -> Result<Self, Error>;

    fn try_grow(&mut self, extra: usize) -> Result<(), Error>;

    /// Reserves additional elements with geometric capacity growth.
    fn try_reserve(&mut self, extra: usize) -> Result<(), Error>;

    /// Reserves one insertion before constructing its value.
    fn try_vacant(&mut self) -> Result<raw::Vacant<'_, T>, Error>;
}

/// Fallible ownership of an already validated UTF-8 string.
pub trait StrExt {
    fn try_to_owned(&self) -> Result<String, Exhausted>;
}

impl StrExt for str {
    fn try_to_owned(&self) -> Result<String, Exhausted> {
        array::raw::try_string(self)
    }
}

impl<T> VecExt<T> for Vec<T> {
    fn try_vacant(&mut self) -> Result<raw::Vacant<'_, T>, Error> {
        raw::Vacant::reserve(self)
    }

    fn try_new(cap: usize) -> Result<Self, Error> {
        Ok(array::Plan::try_new(cap)?.try_vec()?)
    }

    fn try_reserve(&mut self, extra: usize) -> Result<(), Error> {
        alloc::raw::Layout::<T>::try_grow::<true>(self, extra)
    }

    fn try_grow(&mut self, extra: usize) -> Result<(), Error> {
        alloc::raw::Layout::<T>::try_grow::<false>(self, extra)
    }
}
