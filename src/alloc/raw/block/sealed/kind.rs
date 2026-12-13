use std::mem;

use crate::alloc::{self, plane};

pub trait Kind {
    type Item<E: alloc::raw::Shape + ?Sized>;
    type Axis;

    fn span<E: alloc::raw::Shape + ?Sized>(extent: &E) -> (usize, usize);

    fn after<E: alloc::raw::Shape + ?Sized, T>(extent: &E) -> usize {
        let (offset, len) = Self::span(extent);
        (offset + mem::size_of::<Self::Item<E>>() * len).next_multiple_of(mem::align_of::<T>())
    }
}

impl Kind for plane::Root {
    type Item<E: alloc::raw::Shape + ?Sized> = E::Root;
    type Axis = plane::Root;

    fn span<E: alloc::raw::Shape + ?Sized>(extent: &E) -> (usize, usize) {
        (0, extent.len())
    }
}

impl Kind for plane::Tail {
    type Item<E: alloc::raw::Shape + ?Sized> = E::Tail;
    type Axis = plane::Tail;

    fn span<E: alloc::raw::Shape + ?Sized>(extent: &E) -> (usize, usize) {
        (extent.offset(), extent.tail_len())
    }
}

impl Kind for plane::Extra {
    type Item<E: alloc::raw::Shape + ?Sized> = E::Extra;
    type Axis = plane::Root;

    fn span<E: alloc::raw::Shape + ?Sized>(extent: &E) -> (usize, usize) {
        (extent.extra(), extent.len())
    }
}

impl Kind for plane::Last {
    type Item<E: alloc::raw::Shape + ?Sized> = E::Last;
    type Axis = plane::Root;

    fn span<E: alloc::raw::Shape + ?Sized>(extent: &E) -> (usize, usize) {
        (extent.last(), extent.len())
    }
}
