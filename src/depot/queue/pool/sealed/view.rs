use std::mem;

use crate::depot::{self, arena::linked, capacity, index::Initialized, queue::pool};

/// Shared access retaining one exact FIFO lane and its original owner borrow.
pub struct View<'a, T, S = (), const TRACK: bool = true> {
    pub(in crate::depot::queue::pool) store: &'a linked::raw::Store<T>,
    pub(in crate::depot::queue::pool) slot: &'a crate::depot::raw::QueueSlot<S>,
}

impl<'a, T, S, const TRACK: bool> View<'a, T, S, TRACK> {
    pub(in crate::depot::queue::pool) const fn new(
        store: &'a linked::raw::Store<T>,
        slot: &'a crate::depot::raw::QueueSlot<S>,
    ) -> Self {
        Self { store, slot }
    }

    pub const fn len(self) -> usize {
        self.count().get()
    }

    pub const fn count(self) -> capacity::Count {
        self.slot.queue.count()
    }

    pub const fn is_empty(self) -> bool {
        self.slot.queue.is_empty()
    }

    fn end(self, index: Option<linked::raw::Index>) -> Option<&'a T> {
        // SAFETY: both callers project an endpoint of this view's retained queue.
        Some(unsafe { self.store.value(index?) })
    }

    pub fn front(self) -> Option<&'a T> {
        self.end(self.slot.queue.links.head())
    }

    pub fn back(self) -> Option<&'a T> {
        self.end(self.slot.queue.links.back())
    }

    pub fn iter(self) -> linked::Iter<'a, T> {
        unsafe { linked::Iter::new(self.store, self.slot.queue.links.head_raw()) }
    }

    pub const fn state(self) -> &'a S {
        &self.slot.state
    }
}

/// Consumes the exclusive capability while retaining its original owner borrow.
impl<'a, T, S, const TRACK: bool> From<pool::Lane<'a, T, S, TRACK>> for View<'a, T, S, TRACK> {
    fn from(lane: pool::Lane<'a, T, S, TRACK>) -> Self {
        Self::new(lane.store, lane.slot)
    }
}

/// Reborrows the retained lane without consuming its exclusive capability.
impl<'a, T, S, const TRACK: bool> From<&'a pool::Lane<'_, T, S, TRACK>> for View<'a, T, S, TRACK> {
    fn from(lane: &'a pool::Lane<'_, T, S, TRACK>) -> Self {
        Self::new(lane.store, lane.slot)
    }
}

// SAFETY: the key names a live member of this retained lane's unchanged partition.
unsafe impl<'a, T, S, const TRACK: bool> depot::raw::Project<linked::raw::Index>
    for View<'a, T, S, TRACK>
{
    type Output = linked::Iter<'a, T>;

    fn project(
        live: depot::raw::Proof<(Self, linked::raw::Index), Initialized<()>>,
    ) -> Self::Output {
        let (view, index) = live.into_inner();
        unsafe { linked::Iter::new(view.store, index) }
    }
}

impl<T, S, const TRACK: bool> Clone for View<'_, T, S, TRACK> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, S, const TRACK: bool> Copy for View<'_, T, S, TRACK> {}

const _: () = assert!(mem::size_of::<View<'static, u64>>() == 2 * mem::size_of::<usize>());
