use std::alloc::Layout;

use crate::alloc::{self, plane};

/// # Safety
/// Immutable members describe one representable allocation of aligned, disjoint Root/Tail/Extra/Last planes in order, starting Root at zero.
/// Offsets stay within `layout()`; every plane has `len()` elements except Tail, which has `tail_len()`.
pub unsafe trait Shape {
    type Root;
    type Tail;
    type Extra;
    type Last;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn len(&self) -> usize;

    fn tail_len(&self) -> usize {
        self.len()
    }

    fn offset(&self) -> usize {
        <plane::Root as alloc::raw::Kind>::after::<Self, Self::Tail>(self)
    }

    fn extra(&self) -> usize {
        <plane::Tail as alloc::raw::Kind>::after::<Self, Self::Extra>(self)
    }

    fn last(&self) -> usize {
        <plane::Extra as alloc::raw::Kind>::after::<Self, Self::Last>(self)
    }

    fn layout(&self) -> Layout {
        alloc::raw::Layout::<Self::Last>::shape(self)
    }
}
