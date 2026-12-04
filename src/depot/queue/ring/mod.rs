//! Exact-capacity local ring queues.

use std::{iter, mem, num::NonZero, slice};

pub use full::Full;
pub use lease::Lease;
pub use pool::Pool;

use crate::{
    alloc::array,
    depot::{capacity, queue::ring},
    mem::slot,
};

mod full;
pub mod inline;

mod lease;
mod pool;
mod state;
pub use state::State;

/// An exclusive FIFO with one exact, fixed backing allocation.
pub struct Fifo<T> {
    pub(in crate::depot) block: array::raw::Block<mem::MaybeUninit<T>, capacity::Count>,
    pub(in crate::depot) state: ring::State<u32>,
}

/// The initialized front tied to an exclusive queue borrow.
#[must_use]
pub struct Front<'a, S: ?Sized> {
    pub(in crate::depot::queue::ring) source: &'a mut S,
}

/// One queue vacancy tied to its exclusive owner borrow.
#[must_use]
pub struct Vacant<'a, S: ?Sized> {
    pub(in crate::depot::queue::ring) source: &'a mut S,
}

impl<T> Fifo<T> {
    /// Allocates exactly `capacity` entries.
    pub fn try_new(capacity: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            block: array::raw::Block::try_new(capacity, ())?,
            state: ring::State::EMPTY,
        })
    }

    /// Allocates a nonempty domain and queues the optional first value.
    pub fn try_with(capacity: NonZero<u32>, first: Option<T>) -> Result<Self, crate::alloc::Error> {
        let mut queue = Self::try_new(capacity::Count::new(capacity.get()))?;
        if let Some(first) = first {
            // SAFETY: the retained nonzero capacity admits this first value.
            unsafe { crate::depot::raw::RingEdit::vacant_raw(&mut queue) }.push_back(first);
        }
        Ok(queue)
    }

    pub fn vacant(&mut self) -> Option<Vacant<'_, Fifo<T>>> {
        self.try_vacant().ok()
    }

    pub fn try_vacant(&mut self) -> Result<Vacant<'_, Fifo<T>>, ring::Full> {
        let capacity = *self.block.extent();
        if self.state.len() == capacity.get() {
            return Err(ring::Full { capacity });
        }
        Ok(ring::Vacant { source: self })
    }

    pub fn push_back(&mut self, value: T) -> Result<(), T> {
        let Some(vacant) = self.vacant() else {
            return Err(value);
        };
        vacant.push_back(value);
        Ok(())
    }

    pub fn pop_front(&mut self) -> Option<T> {
        Some(self.front_entry()?.remove())
    }

    /// Borrows the current front exclusively so inspection and removal refer
    /// to the same entry without a second occupancy check.
    pub fn front_entry(&mut self) -> Option<Front<'_, Fifo<T>>> {
        if self.state.is_empty() {
            return None;
        }
        Some(ring::Front { source: self })
    }

    pub fn clear(&mut self) {
        if !self.state.is_empty() {
            // SAFETY: the exclusive owner destroys both initialized runs once.
            unsafe { crate::depot::raw::RingEdit::drop_values(self) };
            self.state = ring::State::EMPTY;
        }
    }

    pub const fn capacity(&self) -> usize {
        self.block.extent().get()
    }

    pub fn len(&self) -> usize {
        self.state.len()
    }

    pub fn count(&self) -> capacity::Count {
        self.state.count()
    }

    pub fn is_empty(&self) -> bool {
        self.state.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.state.is_full(self.capacity())
    }

    pub fn front(&self) -> Option<&T> {
        if self.state.is_empty() {
            return None;
        }
        // SAFETY: this nonempty FIFO's shared borrow retains its initialized head.
        Some(unsafe { crate::depot::raw::RingEdit::first(self) })
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        if index >= self.state.len() {
            return None;
        }
        let position = unsafe { self.state.position(self.capacity(), index) };
        // SAFETY: the bounds check admits this initialized logical offset.
        Some(unsafe { &*self.block.as_ptr().add(position).cast::<T>() })
    }

    pub fn as_slices(&self) -> (&[T], &[T]) {
        let state = self.state;
        let (start, [front, back]) = state.prefix(self.capacity(), state.len());
        let entries = self.block.as_ptr().cast::<T>();
        // SAFETY: this FIFO retains the two exact initialized runs for this borrow.
        unsafe {
            (
                slice::from_raw_parts(entries.add(start), front),
                slice::from_raw_parts(entries, back),
            )
        }
    }
}

impl<'a, S: crate::depot::raw::RingEdit + ?Sized> Front<'a, S> {
    /// # Safety
    /// This exact exclusive source retains an initialized front.
    pub(in crate::depot) unsafe fn new(source: &'a mut S) -> Self {
        Self { source }
    }

    pub fn get(&self) -> &S::Item {
        // SAFETY: Front retains the exact initialized head and original owner.
        unsafe { self.source.first() }
    }

    pub fn get_mut(&mut self) -> &mut S::Item {
        // SAFETY: the exclusive Front borrow protects this initialized payload.
        unsafe {
            let (state, entries) = self.source.parts_mut();
            &mut *entries.as_mut_ptr().add(state.head()).cast::<S::Item>()
        }
    }

    pub fn remove(self) -> S::Item {
        self.detach().into_inner()
    }

    pub fn take(self) -> (S::Item, ring::Vacant<'a, S>) {
        let source = self.source;
        let value = ring::Front { source }.remove();
        (value, ring::Vacant { source })
    }

    /// Removes and destroys this initialized front in place.
    pub fn discard(self) {
        drop(self.detach());
    }

    /// Unlinks the front while retaining its exact initialized backing.
    pub fn detach(self) -> slot::Occupied<'a, S::Item> {
        // SAFETY: this Front still owns its initialized payload.
        unsafe { self.into_uninit().assume_init() }
    }

    /// Unlinks the front without reading or dropping its payload.
    pub fn into_uninit(self) -> slot::raw::Vacant<'a, S::Item> {
        // SAFETY: Front carries nonempty admission under the exclusive owner.
        unsafe {
            let (state, entries) = self.source.parts_mut();
            let index = state.pop_front(entries.len());
            slot::raw::Vacant::new(entries.get_unchecked_mut(index))
        }
    }
}

impl<'a, S: crate::depot::raw::RingEdit + ?Sized> Vacant<'a, S> {
    /// # Safety
    /// This exact exclusive source retains one vacant slot.
    pub(in crate::depot) unsafe fn new(source: &'a mut S) -> Self {
        Self { source }
    }

    pub fn push_back(self, value: S::Item) {
        self.slot::<false>().write(value);
    }

    pub fn push_front(self, value: S::Item) {
        self.slot::<true>().write(value);
    }

    fn slot<const FRONT: bool>(self) -> &'a mut mem::MaybeUninit<S::Item> {
        // SAFETY: the consumed vacancy retains this exclusive owner and one spare slot.
        unsafe {
            let (state, entries) = self.source.parts_mut();
            let index = state.push::<FRONT>(entries.len());
            entries.get_unchecked_mut(index)
        }
    }
}

impl<T> Drop for Fifo<T> {
    fn drop(&mut self) {
        // SAFETY: Drop is the terminal exclusive owner of both resident runs.
        unsafe { crate::depot::raw::RingEdit::drop_values(self) };
    }
}

const _: () = {
    assert!(mem::size_of::<Fifo<u64>>() == 3 * mem::size_of::<usize>());
    assert!(mem::size_of::<Front<'static, Fifo<u64>>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Front<'static, Fifo<u64>>>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<Vacant<'static, Fifo<u64>>>() == mem::size_of::<usize>());
};

impl<'a, T> IntoIterator for &'a Fifo<T> {
    type Item = &'a T;
    type IntoIter = iter::Chain<slice::Iter<'a, T>, slice::Iter<'a, T>>;

    fn into_iter(self) -> Self::IntoIter {
        let (front, back) = self.as_slices();
        front.iter().chain(back)
    }
}

impl<'a, T> IntoIterator for &'a mut Fifo<T> {
    type Item = &'a mut T;
    type IntoIter = iter::Chain<slice::IterMut<'a, T>, slice::IterMut<'a, T>>;

    fn into_iter(self) -> Self::IntoIter {
        // SAFETY: changing FIFO values preserves its state and capacity.
        let (front, back) = unsafe { crate::depot::raw::RingEdit::slices_mut(self) };
        front.iter_mut().chain(back)
    }
}
