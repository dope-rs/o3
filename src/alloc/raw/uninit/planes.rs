use std::ptr;

use crate::alloc::{self, array};

pub trait Planes<E: alloc::raw::Shape, D: alloc::raw::Done<E> = ()> {
    type Item;
    type Place: array::raw::Place<Item = Self::Item>;
    type Axis;
    type Stage<N: alloc::raw::Done<E>>: alloc::raw::Done<E>;

    fn count(extent: &E) -> usize;

    fn place(lot: &alloc::raw::Lot<E>) -> Self::Place;
}

impl<E, D, P> Planes<E, D> for P
where
    E: alloc::raw::Shape,
    D: alloc::raw::Done<E> + super::Absent<P>,
    P: alloc::raw::Kind,
{
    type Item = P::Item<E>;
    type Place = ptr::NonNull<P::Item<E>>;
    type Axis = P::Axis;
    type Stage<N: alloc::raw::Done<E>> = (N, P);

    fn count(extent: &E) -> usize {
        P::span(extent).1
    }

    fn place(lot: &alloc::raw::Lot<E>) -> Self::Place {
        lot.plane::<P>().cast()
    }
}

impl<E: alloc::raw::Shape, D: alloc::raw::Done<E>, K, J> Planes<E, D> for (K, J)
where
    K: Planes<E, D>,
    J: Planes<E, K::Stage<D>, Axis = K::Axis>,
{
    type Item = (K::Item, J::Item);
    type Place = (K::Place, J::Place);
    type Axis = K::Axis;
    type Stage<N: alloc::raw::Done<E>> = J::Stage<K::Stage<N>>;

    fn count(extent: &E) -> usize {
        K::count(extent)
    }

    fn place(lot: &alloc::raw::Lot<E>) -> Self::Place {
        (K::place(lot), J::place(lot))
    }
}
