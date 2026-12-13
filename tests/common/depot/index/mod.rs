use std::{cell::Cell, collections, num::NonZero};

use crate::common::alloc::system::Tracker;
use o3::depot::{
    self,
    index::bitmap::{self, Access as _},
};

pub mod capacity;
pub mod identity;

/// The singleton numeric domain containing only offset zero.
#[derive(Clone, Copy, Debug)]
pub struct Zero;

// SAFETY: the sole value and offset zero form an exact bijection; both
// conversions return constants without callbacks, panics, or reentry.
unsafe impl depot::raw::Compact for Zero {
    const MAX: u32 = 0;

    fn into_raw(self) -> u32 {
        0
    }

    unsafe fn from_raw(_: u32) -> Self {
        Self
    }
}

/// Exact owned planes for bitmap ownership and hierarchy contracts.
pub struct Bitmap<N: Copy + Into<u32> = u32, W: bitmap::Width = usize> {
    shape: bitmap::Shape<N, W>,
    words: Vec<bitmap::Word<W>>,
}

impl<N: Copy + Into<u32>, W: bitmap::Width> Bitmap<N, W> {
    pub fn try_new(
        shape: bitmap::Shape<N, W>,
        fill: bitmap::Fill,
    ) -> Result<Self, collections::TryReserveError> {
        let mut words = Vec::new();
        words.try_reserve_exact(shape.words())?;
        words.extend(shape.fill(fill));
        Ok(Self { shape, words })
    }
}

impl<W: bitmap::Width> Bitmap<u32, W> {
    pub fn levels() -> [bitmap::Shape<u32, W>; 6] {
        let radix = W::BITS;
        let mut bits = u64::from(u32::MAX);
        let mut words = 0;
        while bits != 1 {
            bits = bits.div_ceil(u64::from(radix));
            words += bits;
        }
        assert_eq!(bitmap::Shape::<u32, W>::new(u32::MAX).words() as u64, words);
        [
            (0, 0),
            (1, 1),
            (radix, 1),
            (radix + 1, 3),
            (radix * radix, radix + 1),
            (radix * radix + 1, radix + 4),
        ]
        .map(|(bits, words)| {
            let shape = bitmap::Shape::<u32, W>::new(bits);
            assert_eq!(
                (shape.bits(), shape.words()),
                (bits as usize, words as usize)
            );
            if let Some(bits) = NonZero::new(bits) {
                assert_eq!(
                    bitmap::Shape::<NonZero<u32>, W>::new(bits).words(),
                    shape.words()
                );
            }
            shape
        })
    }

    pub fn check_full(&mut self) -> Result<(), depot::Bounds> {
        let bits = self.shape.bits();
        let before = Tracker::begin();
        for index in 0..bits {
            let member = (&mut *self).pop_from((), 0);
            assert_eq!(member.map(|row| row.index()), Some(index));
        }
        assert!(self.is_empty(()));
        assert!((&*self).pop_from((), usize::MAX).is_none());
        assert!((&*self).find((), bits).is_none());
        if let Some(last) = bits.checked_sub(1) {
            bitmap::raw::Row::try_new(&*self, last)?.update::<true>(());
            assert_eq!((&*self).find((), 0).map(|row| row.index()), Some(last));
        }
        before.finish().assert_idle();
        Ok(())
    }
}

// SAFETY: initialization and every mutation preserve the immutable exact shape.
unsafe impl<N: Copy + Into<u32>, W: bitmap::Width> bitmap::raw::Words<W> for Bitmap<N, W> {
    type Plane = ();
    type Size = N;

    fn shape(&self) -> bitmap::Shape<N, W> {
        self.shape
    }

    fn words(&self, (): ()) -> &[bitmap::Word<W>] {
        &self.words
    }
}

pub struct Borrowed<'a> {
    shape: bitmap::Shape,
    cells: &'a [Cell<usize>],
}

// SAFETY: construction retains this exact initialized hierarchy for the borrowed cells.
unsafe impl bitmap::raw::Words for Borrowed<'_> {
    type Plane = ();
    type Size = u32;

    fn shape(&self) -> bitmap::Shape {
        self.shape
    }

    fn words(&self, (): ()) -> &[bitmap::Word] {
        Self::from_cells(self.cells)
    }
}

impl<'a> Borrowed<'a> {
    /// # Safety
    /// The cells must retain the exact initialized hierarchy and tail bits for
    /// this shape. Only bitmap operations may mutate them.
    pub unsafe fn new(shape: bitmap::Shape, cells: &'a [Cell<usize>]) -> Self {
        Self { shape, cells }
    }
}
