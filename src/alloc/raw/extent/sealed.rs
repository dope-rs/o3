use std::num::NonZero;

use crate::{
    alloc,
    base::num::{self, bounded},
};

unsafe impl<W: num::raw::Width> alloc::raw::Extent for W {
    fn len(&self) -> usize {
        self.offset()
    }
}

unsafe impl alloc::raw::Extent for NonZero<u32> {
    fn len(&self) -> usize {
        self.get() as usize
    }
}

unsafe impl alloc::raw::Extent for NonZero<u16> {
    fn len(&self) -> usize {
        usize::from(self.get())
    }
}

unsafe impl alloc::raw::Extent for NonZero<usize> {
    fn len(&self) -> usize {
        self.get()
    }
}

// SAFETY: a copy of the admitted count has the same allocation length.
unsafe impl<const MIN: u32, const MAX: u32> alloc::raw::Extent
    for bounded::raw::NonZeroU32<MIN, MAX>
{
    fn len(&self) -> usize {
        self.into_usize()
    }
}

// SAFETY: `0..self` yields exactly `self` ordered indices.
unsafe impl alloc::raw::TailExtent for usize {
    type Index = usize;
}

// SAFETY: the nonzero count is retained; the range yields every u32 index once.
unsafe impl alloc::raw::TailExtent for NonZero<u32> {
    type Index = u32;
}

// SAFETY: the retained count yields every u16 index once in order.
unsafe impl alloc::raw::TailExtent for NonZero<u16> {
    type Index = u16;
}
