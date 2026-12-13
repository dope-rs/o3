use std::{marker::PhantomData, mem, ptr::NonNull};

use crate::depot::queue::ring;

#[derive(Debug)]
pub struct Plane<A: ring::raw::Access> {
    pub(super) base: NonNull<A::Entry>,
    pub(super) mask: u32,
    pub position: u32,
    pub state: A,
}

impl<A: ring::raw::Access> Plane<A> {
    /// # Safety
    /// Keep the aligned power-of-two array of `mask + 1` entries live through all loans.
    /// Issue private permits only for this position and the exact access and representation below.
    pub unsafe fn new(base: NonNull<A::Entry>, mask: u32, position: u32, state: A) -> Self {
        Self {
            base,
            mask,
            position,
            state,
        }
    }

    /// The acquired slot stays initialized and repeatably readable as T without moving ownership.
    pub fn front<'a, T>(
        &'a mut self,
        _: A::Permit<ring::raw::Peek<'a, A, T>>,
    ) -> ring::raw::Peek<'a, A, T> {
        Self::layout::<T>();
        ring::raw::Peek(self, PhantomData)
    }

    /// Own N writable slots disjoint from the source. T can be bitwise copied as Entry
    /// without transferring ownership. A single Entry also permits initialized editing.
    pub fn reserve<'a, T, const N: usize>(
        &'a mut self,
        _: A::Permit<ring::raw::Reservation<'a, A, T, N>>,
    ) -> ring::raw::Reservation<'a, A, T, N> {
        Self::layout::<T>();
        ring::raw::Reservation(self, PhantomData)
    }

    fn layout<T>() {
        const {
            assert!(mem::size_of::<T>() == mem::size_of::<A::Entry>());
            assert!(mem::align_of::<T>() == mem::align_of::<A::Entry>());
            assert!(!mem::needs_drop::<T>() && !mem::needs_drop::<A::Entry>());
        }
    }

    pub(super) fn start(&self) -> usize {
        (self.position & self.mask) as usize
    }
}
