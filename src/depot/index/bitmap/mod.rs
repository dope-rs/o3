//! Owner-bound hierarchical occupancy bits.

pub use error::Error;
pub use fill::Fill;
pub use shape::Shape;
mod width;
pub use width::Width;

mod error;
mod fill;
pub mod raw;
mod word;
pub use word::Word;

mod shape;

use std::num::NonZero;

use std::marker;

/// Safe traversal of a retained, proven bitmap hierarchy.
pub trait Access<W: Width = usize>: crate::depot::raw::Words<W> {
    fn first(
        &mut self,
        plane: Self::Plane,
    ) -> Option<raw::Row<&mut Self, Self::Plane, raw::Occupied, W>>
    where
        Self: Sized + crate::depot::raw::Bitmap<W>,
    {
        let row = Access::find(self, plane, 0)?;
        Some(row.with_plane(plane).with_phase())
    }

    fn is_empty(&self, plane: Self::Plane) -> bool {
        self.words(plane)
            .last()
            .is_none_or(|word| word.value.get() == W::ZERO)
    }

    fn find(self, plane: Self::Plane, start: usize) -> Option<raw::Row<Self, (), (), W>>
    where
        Self: Sized,
    {
        let level = raw::Level::new(&self, plane);
        let index = level.find(start)?.0;
        Some(raw::Row {
            source: self,
            index,
            plane: (),
            phase: marker::PhantomData,
        })
    }

    fn pop_from(
        self,
        plane: Self::Plane,
        start: usize,
    ) -> Option<raw::Row<Self, Self::Plane, raw::Removed, W>>
    where
        Self: Sized,
    {
        let capacity = NonZero::new(self.shape().bits())?;
        raw::pop_from(self, plane, start % capacity)
    }
}

impl<W: Width, S: crate::depot::raw::Words<W> + ?Sized> Access<W> for S {}
