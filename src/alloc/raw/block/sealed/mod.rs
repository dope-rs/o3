use std::{mem, ptr, slice};

use crate::alloc::{self, Exhausted, plane};
pub(in crate::alloc::raw) use kind::Kind;

mod kind;

pub struct Lot<E: alloc::raw::Shape> {
    memory: ptr::NonNull<u8>,
    pub(in crate::alloc::raw) extent: E,
}

impl<E: alloc::raw::Shape> Lot<E> {
    pub(in crate::alloc::raw) fn try_new(extent: E) -> Result<Self, Exhausted> {
        Ok(Self {
            memory: alloc::raw::Layout::try_allocate(extent.layout())?,
            extent,
        })
    }

    pub(in crate::alloc::raw) fn plane<K: Kind>(&self) -> ptr::NonNull<[K::Item<E>]> {
        let (offset, count) = K::span(&self.extent);
        let start = unsafe { self.memory.add(offset) };
        ptr::NonNull::slice_from_raw_parts(start.cast(), count)
    }

    pub(in crate::alloc::raw) fn block<S, X, R>(self, state: S, extra: X) -> Block<E, S, X, R> {
        Block {
            root: self.memory.cast(),
            tail: self.plane::<plane::Tail>().cast(),
            extent: self.extent,
            state,
            extra,
        }
    }
}

pub trait Done<E: alloc::raw::Shape> {
    fn release(lot: &Lot<E>);
}

impl<E: alloc::raw::Shape> Done<E> for () {
    fn release(lot: &Lot<E>) {
        unsafe { alloc::raw::Layout::deallocate(lot.extent.layout(), lot.memory) };
    }
}

impl<E: alloc::raw::Shape, D: Done<E>, K: Kind> Done<E> for (D, K) {
    fn release(lot: &Lot<E>) {
        unsafe { ptr::drop_in_place(lot.plane::<K>().as_ptr()) };
        D::release(lot);
    }
}

/// One allocation retaining its plane initialization states and compact extent.
#[derive(Debug)]
#[repr(C)]
pub struct Block<
    E: alloc::raw::Shape,
    S,
    X = (),
    R = mem::MaybeUninit<<E as alloc::raw::Shape>::Root>,
> {
    root: ptr::NonNull<R>,
    tail: ptr::NonNull<E::Tail>,
    extent: E,
    pub state: S,
    extra: X,
}

impl<E: alloc::raw::Shape<Last = ()>, S> Block<E, S, alloc::raw::Initialized, E::Root> {
    pub fn values(&self) -> &[E::Extra] {
        // SAFETY: Shape retains this initialized plane's complete allocation offset.
        let extra = unsafe { self.as_ptr().byte_add(self.extent.extra()).cast() };
        // SAFETY: the initialized plane has the exact root length and owner borrow.
        unsafe { slice::from_raw_parts(extra, self.extent.len()) }
    }
}

impl<E: alloc::raw::Shape, S, X, R> Drop for Block<E, S, X, R> {
    fn drop(&mut self) {
        // SAFETY: this owner drops its complete initialized root plane before
        // releasing the exact allocation retained by its immutable Shape.
        unsafe {
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(
                self.root.as_ptr(),
                self.extent.len(),
            ));
            alloc::raw::Layout::deallocate(self.extent.layout(), self.root);
        }
    }
}

impl<E: alloc::raw::Shape, S, X, R> Block<E, S, X, R> {
    /// The root allocation pointer without borrowing its elements.
    pub(crate) const fn as_ptr(&self) -> *mut R {
        self.root.as_ptr()
    }

    pub const fn extent(&self) -> &E {
        &self.extent
    }

    pub fn tail(&self) -> &[E::Tail] {
        // SAFETY: every constructor initializes exactly `tail_len` Tail values
        // at the aligned disjoint offset retained by this Shape, and the shared
        // borrow keeps the owning allocation live.
        unsafe { slice::from_raw_parts(self.tail.as_ptr(), self.extent.tail_len()) }
    }

    /// Exclusively borrows the inline state and both disjoint initialized planes.
    pub fn parts_mut(&mut self) -> (&mut S, &mut [R], &mut [E::Tail]) {
        // SAFETY: construction retains initialized R and Tail planes in Shape's
        // disjoint allocation, separate from the exclusively borrowed inline state.
        unsafe {
            (
                &mut self.state,
                slice::from_raw_parts_mut(self.root.as_ptr(), self.extent.len()),
                slice::from_raw_parts_mut(self.tail.as_ptr(), self.extent.tail_len()),
            )
        }
    }
}

impl<E: alloc::raw::Shape, S, X, R> AsRef<[R]> for Block<E, S, X, R> {
    fn as_ref(&self) -> &[R] {
        // SAFETY: construction initializes exactly `len` R values at `root` in
        // the Shape's first aligned, disjoint plane, and the shared borrow keeps
        // them initialized for its whole duration.
        unsafe { slice::from_raw_parts(self.root.as_ptr(), self.extent.len()) }
    }
}

impl<E: alloc::raw::Shape, S, X, R> AsMut<[R]> for Block<E, S, X, R> {
    fn as_mut(&mut self) -> &mut [R] {
        // SAFETY: the exclusive borrow covers the initialized root plane.
        unsafe { slice::from_raw_parts_mut(self.root.as_ptr(), self.extent.len()) }
    }
}

type Split<'a, S, R, T, X> = (
    &'a mut S,
    &'a mut [mem::MaybeUninit<R>],
    &'a mut [T],
    &'a mut [X],
);

impl<E: alloc::raw::Shape, S> Block<E, S, ptr::NonNull<E::Extra>, mem::MaybeUninit<E::Root>> {
    unsafe fn plane_mut<'a>(extra: ptr::NonNull<E::Extra>, len: usize) -> &'a mut [E::Extra] {
        unsafe { slice::from_raw_parts_mut(extra.as_ptr(), len) }
    }

    pub fn split_mut(&mut self) -> Split<'_, S, E::Root, E::Tail, E::Extra> {
        let extra = self.extra;
        let (state, root, tail) = self.parts_mut();
        let values = unsafe { Self::plane_mut(extra, root.len()) };
        (state, root, tail, values)
    }

    pub fn values(&self) -> &[E::Extra] {
        // SAFETY: the `Uninit::finish` contract retains this initialized
        // `len`-element Extra plane at its admitted address; the borrow
        // keeps the plane and owner live.
        unsafe { slice::from_raw_parts(self.extra.as_ptr(), self.extent.len()) }
    }

    pub fn values_mut(&mut self) -> &mut [E::Extra] {
        unsafe { Self::plane_mut(self.extra, self.extent.len()) }
    }
}

impl<E: alloc::raw::Rows, S> Block<E, S, alloc::raw::Pair<E>> {
    pub fn extra(&self) -> (&[E::Extra], &[E::Last]) {
        // SAFETY: the `(NonNull<E::Extra>, NonNull<E::Last>)` state is produced
        // only by `finish`, which initialized both equal-length auxiliary
        // planes through Rows at these disjoint Shape offsets; the shared borrow
        // keeps the owning allocation and both planes live.
        unsafe {
            (
                slice::from_raw_parts(self.extra.0.as_ptr(), self.extent.len()),
                slice::from_raw_parts(self.extra.1.as_ptr(), self.extent.len()),
            )
        }
    }

    pub fn extra_mut(&mut self) -> (&mut [E::Extra], &mut [E::Last]) {
        // SAFETY: Shape proves both initialized auxiliary planes are disjoint
        // and each has exactly len entries in this exclusive allocation borrow.
        unsafe {
            (
                slice::from_raw_parts_mut(self.extra.0.as_ptr(), self.extent.len()),
                slice::from_raw_parts_mut(self.extra.1.as_ptr(), self.extent.len()),
            )
        }
    }
}
