use std::ptr;

use crate::alloc::{self, array};

pub trait Planes<E: alloc::raw::Shape> {
    type Item;
    type Place: array::raw::Place<Item = Self::Item>;
    type Axis;
    type Stage<D: alloc::raw::Done<E>>: alloc::raw::Done<E>;

    fn count(extent: &E) -> usize;

    fn place(lot: &alloc::raw::Lot<E>) -> Self::Place;
}

impl<E: alloc::raw::Shape, K: alloc::raw::Kind> Planes<E> for K {
    type Item = K::Item<E>;
    type Place = ptr::NonNull<K::Item<E>>;
    type Axis = K::Axis;
    type Stage<D: alloc::raw::Done<E>> = (D, K);

    fn count(extent: &E) -> usize {
        K::span(extent).1
    }

    fn place(lot: &alloc::raw::Lot<E>) -> Self::Place {
        lot.plane::<K>().cast()
    }
}

impl<E: alloc::raw::Shape, K: Planes<E>, J: Planes<E, Axis = K::Axis>> Planes<E> for (K, J) {
    type Item = (K::Item, J::Item);
    type Place = (K::Place, J::Place);
    type Axis = K::Axis;
    type Stage<D: alloc::raw::Done<E>> = J::Stage<K::Stage<D>>;

    fn count(extent: &E) -> usize {
        K::count(extent)
    }

    fn place(lot: &alloc::raw::Lot<E>) -> Self::Place {
        (K::place(lot), J::place(lot))
    }
}
