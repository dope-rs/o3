use crate::{alloc, buffer::storage::provided};
use std::{cell::Cell, num::NonZero, ptr};

pub trait Mode<T> {
    type Layout: provided::raw::Layout;
    type Free<E>;
    type Extent: alloc::raw::TailExtent + Into<NonZero<u32>>;

    fn ordinal(index: usize) -> <Self::Layout as provided::raw::Layout>::Ordinal;
}

impl<T, L: provided::raw::Layout> Mode<T> for L {
    type Layout = L;
    type Free<E> = Cell<Option<ptr::NonNull<E>>>;
    type Extent = NonZero<u32>;

    fn ordinal(_: usize) -> L::Ordinal {
        alloc::Blank::BLANK
    }
}
