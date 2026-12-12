use std::{marker, mem, ptr};

pub(in crate::alloc) use planes::Planes;

use crate::alloc::{self, Exhausted, array, plane};

mod planes;

/// An unpublished allocation whose planes can only be borrowed uninitialized.
/// Dropping it releases the backing. Callers retire any initialized values before abandoning it.
pub struct Uninit<E: alloc::raw::Shape, D: alloc::raw::Done<E> = (), K = ()> {
    lot: alloc::raw::Lot<E>,
    stage: marker::PhantomData<(D, K)>,
}

impl<E: alloc::raw::Shape, D: alloc::raw::Done<E>, K: Planes<E>> array::raw::Site
    for Uninit<E, D, K>
{
    type Item = K::Item;
    type Place = K::Place;
    type Full = Uninit<E, K::Stage<D>>;

    fn extent(&self) -> usize {
        K::count(&self.lot.extent)
    }

    fn place(&mut self) -> K::Place {
        K::place(&self.lot)
    }

    fn settle(self, _: array::raw::Filled<Self>) -> Uninit<E, K::Stage<D>> {
        self.stage()
    }
}

impl<E: alloc::raw::Shape, D: alloc::raw::Done<E>, K> Uninit<E, D, K> {
    pub fn plane<J: alloc::raw::Kind>(&self) -> ptr::NonNull<[J::Item<E>]> {
        self.lot.plane::<J>()
    }

    fn into_lot(self) -> alloc::raw::Lot<E> {
        let owner = mem::ManuallyDrop::new(self);
        // SAFETY: ownership of the shape and allocation moves once into the initialized block.
        unsafe { ptr::read(&owner.lot) }
    }

    fn stage<N: alloc::raw::Done<E>, J>(self) -> Uninit<E, N, J> {
        Uninit {
            lot: self.into_lot(),
            stage: marker::PhantomData,
        }
    }
}

impl<E: alloc::raw::Shape, D: alloc::raw::Done<E>> Uninit<E, D> {
    pub fn fill<K: Planes<E>>(self) -> array::raw::Fill<Uninit<E, D, K>> {
        array::raw::Fill::new(self.stage())
    }
}

type Rooted = ((), plane::Root);

impl<E: alloc::raw::Shape> Uninit<E, (Rooted, plane::Tail)> {
    pub fn finish<S>(self, state: S) -> alloc::raw::Block<E, S, (), E::Root> {
        const { assert!(!mem::needs_drop::<E::Tail>()) };
        unsafe { self.stage::<(), ()>().finish(state, ()) }
    }
}

impl<E: alloc::raw::Shape<Last = ()>> Uninit<E, ((Rooted, plane::Extra), plane::Tail)> {
    pub fn finish<S>(self, state: S) -> alloc::raw::Block<E, S, alloc::raw::Initialized, E::Root> {
        const {
            assert!(!mem::needs_drop::<E::Tail>());
            assert!(!mem::needs_drop::<E::Extra>());
        };
        unsafe { self.stage::<(), ()>().finish(state, alloc::raw::Initialized) }
    }
}

impl<E: alloc::raw::Rows<Tail = mem::MaybeUninit<T>>, T>
    Uninit<E, (((), plane::Extra), plane::Last)>
{
    pub fn finish<S>(self, state: S) -> alloc::raw::Parts<E, S> {
        const {
            assert!(!mem::needs_drop::<E::Extra>());
            assert!(!mem::needs_drop::<E::Last>());
        };
        let extra = self.lot.plane::<plane::Extra>().cast();
        let last = self.lot.plane::<plane::Last>().cast();
        unsafe { self.stage::<(), ()>().finish(state, (extra, last)) }
    }
}

impl<E: alloc::raw::Shape> Uninit<E> {
    pub fn try_new(extent: E) -> Result<Self, Exhausted> {
        Ok(Self {
            lot: alloc::raw::Lot::try_new(extent)?,
            stage: marker::PhantomData,
        })
    }

    pub fn planes_mut(&mut self) -> Arrays<'_, E::Root, E::Tail, E::Extra, E::Last> {
        let root = self.lot.plane::<plane::Root>().as_ptr() as *mut [mem::MaybeUninit<E::Root>];
        let tail = self.lot.plane::<plane::Tail>().as_ptr() as *mut [mem::MaybeUninit<E::Tail>];
        let extra = self.lot.plane::<plane::Extra>().as_ptr() as *mut [mem::MaybeUninit<E::Extra>];
        let last = self.lot.plane::<plane::Last>().as_ptr() as *mut [mem::MaybeUninit<E::Last>];
        // SAFETY: the shape proves four aligned, disjoint planes in this exclusively borrowed allocation.
        unsafe { (&mut *root, &mut *tail, &mut *extra, &mut *last) }
    }

    /// # Safety
    /// Root has R's exact layout and initialization, Tail is initialized, and
    /// extra retains the auxiliary planes' locations and initialization states.
    pub unsafe fn finish<S, X, R>(self, state: S, extra: X) -> alloc::raw::Block<E, S, X, R> {
        let tail = self.lot.plane::<plane::Tail>().cast();
        self.into_lot().block(tail, state, extra)
    }
}

type Arrays<'a, A, B, C, D> = (
    &'a mut [mem::MaybeUninit<A>],
    &'a mut [mem::MaybeUninit<B>],
    &'a mut [mem::MaybeUninit<C>],
    &'a mut [mem::MaybeUninit<D>],
);

impl<E: alloc::raw::Shape, D: alloc::raw::Done<E>, K> Drop for Uninit<E, D, K> {
    fn drop(&mut self) {
        D::release(&self.lot);
    }
}
