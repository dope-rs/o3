use std::{alloc::Layout, marker, mem};

use crate::alloc::{self, array};

/// A validated array layout tied to its exact element type and immutable extent.
#[repr(transparent)]
#[derive(Debug)]
pub struct Plan<T, E: alloc::raw::Extent> {
    extent: E,
    value: marker::PhantomData<fn() -> T>,
}

impl<T, E: alloc::raw::Extent> Plan<T, E> {
    pub fn try_new(extent: E) -> Result<Self, alloc::Overflow> {
        alloc::raw::Layout::<T>::try_layout(extent.len())?;
        Ok(Self {
            extent,
            value: marker::PhantomData,
        })
    }

    /// Reuses the layout proof; each new allocation can still exhaust memory.
    pub fn try_allocate<S>(
        self,
        state: S,
    ) -> Result<array::raw::Block<mem::MaybeUninit<T>, E, S>, alloc::Exhausted> {
        Ok(array::raw::Block {
            pointer: alloc::raw::LayoutExt::try_allocate(array::raw::layout(&self))?,
            extent: self.extent,
            state,
        })
    }

    pub const fn extent(&self) -> &E {
        &self.extent
    }
}

impl<T> Plan<T, usize> {
    /// Retains the valid layout of an existing slice with this exact element type.
    pub const fn from_slice(source: &[T]) -> Self {
        Self {
            extent: source.len(),
            value: marker::PhantomData,
        }
    }

    /// Plans geometric reservation without changing the current allocation.
    /// `required` includes the initialized prefix and all additional elements.
    pub fn try_reserve(capacity: usize, required: usize) -> Result<Self, alloc::Overflow> {
        Self::try_new(alloc::raw::Layout::<T>::reserve(capacity, required))
    }

    pub(crate) fn from(len: u8) -> Self {
        const {
            assert!(Layout::array::<T>(u8::MAX as usize).is_ok(), "layout");
        };
        Self {
            extent: usize::from(len),
            value: marker::PhantomData,
        }
    }

    /// Allocates an empty vector while retaining this plan's checked capacity.
    pub fn try_vec(self) -> Result<Vec<T>, alloc::Exhausted> {
        self.try_allocate(()).map(array::raw::spare)
    }
}

impl Plan<u8, usize> {
    /// Allocates an empty UTF-8 string with the already checked byte capacity.
    pub fn try_string(self) -> Result<String, alloc::Exhausted> {
        self.try_allocate(()).map(array::raw::empty)
    }
}

impl<T, E: alloc::raw::Extent> Clone for Plan<T, E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, E: alloc::raw::Extent> Copy for Plan<T, E> {}

const _: () = assert!(mem::size_of::<Plan<u8, usize>>() == mem::size_of::<usize>());
