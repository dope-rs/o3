use crate::{alloc, buffer::storage::provided};
use std::{cell::Cell, num::NonZero, ptr};

pub trait Mode<T> {
    type Layout: provided::raw::Layout;
    type Free<E>;
    type Extent: alloc::raw::TailExtent + Into<NonZero<u32>>;

    fn ordinal(index: usize) -> <Self::Layout as provided::raw::Layout>::Ordinal;
}

impl<T> Mode<T> for Cell<u32> {
    type Layout = Self;
    type Free<E> = Cell<Option<ptr::NonNull<E>>>;
    type Extent = NonZero<u32>;

    fn ordinal(_: usize) -> <Self as provided::raw::Layout>::Ordinal {
        alloc::Blank::BLANK
    }
}
