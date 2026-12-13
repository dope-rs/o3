//! Owner-bound hierarchical occupancy bits.

use std::num::NonZero;

use crate::alloc;

pub use fill::Fill;
pub use shape::Shape;
mod width;
pub use width::Width;

mod fill;
pub mod raw;
mod word;
pub use word::Word;

mod sealed;
pub use sealed::paired::{Entry, Paired, Side};
mod shape;

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Pair(Shape<NonZero<u32>>);

impl Pair {
    pub const fn new(entries: NonZero<u32>) -> Self {
        let base = NonZero::<u32>::MIN.saturating_add((entries.get() - 1) / (usize::BITS / 2));
        Self(Shape::<NonZero<u32>>::new(base))
    }

    pub const fn shape(self) -> Shape<NonZero<u32>> {
        self.0
    }
}

// SAFETY: every copy retains the same packed base and two complete summaries.
unsafe impl alloc::raw::Extent for Pair {
    fn len(&self) -> usize {
        self.0.bits() + 2 * self.0.words()
    }
}

/// Safe traversal of a retained, proven bitmap hierarchy.
pub trait Access<W: Width = usize>: raw::Words<W> {
    fn is_empty(&self, plane: Self::Plane) -> bool {
        self.words(plane)
            .last()
            .is_none_or(|word| word.value.get() == W::ZERO)
    }

    fn find(self, plane: Self::Plane, start: usize) -> Option<raw::Row<Self, (), (), W>>
    where
        Self: Sized,
    {
        raw::Row::find(self, plane, start)
    }

    fn pop_from(
        self,
        plane: Self::Plane,
        start: usize,
    ) -> Option<raw::Row<Self, Self::Plane, raw::Removed, W>>
    where
        Self: Sized,
    {
        raw::Row::pop_from(self, plane, start)
    }
}

impl<W: Width, S: raw::Words<W> + ?Sized> Access<W> for S {}
