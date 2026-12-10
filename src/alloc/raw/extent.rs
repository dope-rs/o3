use std::num::NonZero;

use crate::base::num::bounded;

/// Exact allocation length retained through deallocation.
/// # Safety
/// A value and all its copies must always report the same construction length.
pub unsafe trait Extent: Copy {
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn len(&self) -> usize;
}

unsafe impl Extent for usize {
    fn len(&self) -> usize {
        *self
    }
}

unsafe impl Extent for u16 {
    fn len(&self) -> usize {
        usize::from(*self)
    }
}

unsafe impl Extent for NonZero<u32> {
    fn len(&self) -> usize {
        self.get() as usize
    }
}

unsafe impl Extent for NonZero<u16> {
    fn len(&self) -> usize {
        usize::from(self.get())
    }
}

unsafe impl Extent for NonZero<usize> {
    fn len(&self) -> usize {
        self.get()
    }
}

// SAFETY: a copy of the admitted count has the same allocation length.
unsafe impl<const MIN: u32, const MAX: u32> Extent for bounded::raw::NonZeroU32<MIN, MAX> {
    fn len(&self) -> usize {
        self.into_usize()
    }
}
