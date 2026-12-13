use std::{cell, ptr};

use crate::depot::index::bitmap;

/// # Safety
/// Planes stay stationary and initialized with exact shapes, zero tail bits, and exact nonzero-child summaries.
/// Mutation preserves this; projections return normally without mutation or reentry.
pub unsafe trait Words<W: bitmap::Width = usize> {
    type Plane: Copy;
    type Size: Copy + Into<u32>;

    fn from_cells(cells: &[cell::Cell<W>]) -> &[bitmap::Word<W>]
    where
        Self: Sized,
    {
        // SAFETY: Word transparently wraps Cell<W>; these are the same initialized cells.
        unsafe { &*(ptr::from_ref(cells) as *const [bitmap::Word<W>]) }
    }

    fn shape(&self) -> bitmap::Shape<Self::Size, W>;
    fn words(&self, plane: Self::Plane) -> &[bitmap::Word<W>];

    fn row(entry: bitmap::raw::Row<&Self, (), (), W>, plane: Self::Plane) -> &[bitmap::Word<W>]
    where
        Self: Sized,
    {
        (*entry.source()).words(plane)
    }
}
