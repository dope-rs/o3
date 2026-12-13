use crate::alloc;

/// Proof that an extent describes a zero-length allocation.
pub trait Empty: alloc::raw::Extent {
    const EMPTY: Self;
}

impl Empty for u16 {
    const EMPTY: Self = 0;
}
