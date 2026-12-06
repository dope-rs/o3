use std::cell;

use crate::depot::index::bitmap::Width;

/// An initialized word whose mutations belong to the bitmap hierarchy.
#[repr(transparent)]
pub struct Word<W = usize> {
    pub(in crate::depot::index) value: cell::Cell<W>,
}

impl<W: Width> Word<W> {
    /// Creates an independent empty word.
    pub const fn zero() -> Self {
        Self::new(W::ZERO)
    }

    pub(in crate::depot::index::bitmap) const fn new(value: W) -> Self {
        Self {
            value: cell::Cell::new(value),
        }
    }

    pub(in crate::depot) fn get(&self) -> usize {
        self.value.get().offset()
    }
}

const _: () = {
    assert!(size_of::<Word>() == size_of::<usize>());
    assert!(align_of::<Word>() == align_of::<usize>());
    assert!(size_of::<Word<u32>>() == size_of::<u32>());
    assert!(align_of::<Word<u32>>() == align_of::<u32>());
};
