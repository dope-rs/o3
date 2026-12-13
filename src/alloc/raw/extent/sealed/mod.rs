use std::num::NonZero;

use crate::alloc;

mod extent;

/// Proof that an extent describes a zero-length allocation.
pub trait Empty: alloc::raw::Extent {
    const EMPTY: Self;
}

impl Empty for u16 {
    const EMPTY: Self = 0;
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
