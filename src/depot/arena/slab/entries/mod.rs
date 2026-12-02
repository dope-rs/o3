use std::mem;
use std::{array, cell, convert, ops};

use cycle::Policy;
pub(in crate::depot) use entry::Entry;
pub(in crate::depot::arena::slab) use free::Free;
pub(in crate::depot) use occupied::Occupied;

use crate::{
    alloc,
    base::marker::ThreadBound,
    depot::{
        arena::slab::{
            self, HeapPlane, Plane, Storage,
            key::{self, cycle},
        },
        capacity,
        queue::links,
    },
};

mod entry;
mod free;
mod occupied;

pub(in crate::depot) const NONE: u32 = u32::MAX;

pub(in crate::depot) struct Core<
    T,
    const MAX: u32,
    M: Mode,
    const PARTITIONS: usize = 1,
    S = slab::Heap,
> where
    S: slab::Storage,
{
    pub(in crate::depot) slots: S::Plane<T, MAX, M>,
    pub(super) heads: [cell::Cell<u32>; PARTITIONS],
    live: cell::Cell<u32>,
    _thread: ThreadBound,
}

impl<T, const MAX: u32, M: Mode, const PARTITIONS: usize, S> Core<T, MAX, M, PARTITIONS, S>
where
    S: slab::Storage,
{
    const VALID_PARTITIONS: () = assert!(
        PARTITIONS == 1 || PARTITIONS == 2,
        "slab partition count must be one or two"
    );

    pub(in crate::depot::arena::slab) fn links(
        index: u32,
        count: usize,
    ) -> crate::depot::raw::SlabLinks {
        let () = Self::VALID_PARTITIONS;
        let boundary = count.div_ceil(PARTITIONS);
        let index = index as usize;
        let (start, end) = if index < boundary {
            (0, boundary)
        } else {
            (boundary, count)
        };
        crate::depot::raw::SlabLinks {
            next: if index + 1 == end {
                NONE
            } else {
                index as u32 + 1
            },
            prev: if index == start {
                NONE
            } else {
                index as u32 - 1
            },
        }
    }

    fn from_slots(slots: S::Plane<T, MAX, M>) -> Self {
        let count = slots.capacity();
        let boundary = count.div_ceil(PARTITIONS);
        Self {
            slots,
            heads: array::from_fn(|group| {
                let index = if group == 0 { 0 } else { boundary };
                cell::Cell::new(if S::LAZY || index >= count {
                    NONE
                } else {
                    index as u32
                })
            }),
            live: cell::Cell::new(0),
            _thread: ThreadBound::NEW,
        }
    }

    pub(in crate::depot) fn partition(&self, index: u32) -> &cell::Cell<u32> {
        if PARTITIONS == 1 || (index as usize) < self.slots.capacity().div_ceil(2) {
            &self.heads[0]
        } else {
            &self.heads[1]
        }
    }

    pub(in crate::depot) fn len(&self) -> capacity::Count {
        capacity::Count::new(self.live.get())
    }
}

impl<T, const MAX: u32, M: Mode, const PARTITIONS: usize> Core<T, MAX, M, PARTITIONS> {
    /// Each permanent retirement removes one distinct admitted heap slot.
    pub(in crate::depot) fn remaining(&self) -> capacity::Count {
        capacity::Count::new(
            self.slots
                .count()
                .raw()
                .wrapping_sub(self.slots.retired().map_or(0, cell::Cell::get)),
        )
    }

    pub(in crate::depot) fn refusal(&self) -> slab::Vacancy {
        if self.slots.count() != capacity::Count::EMPTY
            && self.remaining() == capacity::Count::EMPTY
        {
            slab::Vacancy::IdentityExhausted
        } else {
            slab::Vacancy::Full
        }
    }
}

impl<T, const MAX: u32, M: Mode, const PARTITIONS: usize, S> Core<T, MAX, M, PARTITIONS, S>
where
    S: slab::Storage,
    S::Plane<T, MAX, M>: HeapPlane<T, MAX, M>,
{
    pub(in crate::depot) fn try_new(cap: capacity::Count) -> Result<Self, alloc::Error> {
        let () = Self::VALID_PARTITIONS;
        let slots = S::Plane::<T, MAX, M>::try_alloc::<PARTITIONS>(cap)?;
        Ok(Self::from_slots(slots))
    }
}

impl<T, const MAX: u32, M: Mode, const PARTITIONS: usize, const N: usize>
    Core<T, MAX, M, PARTITIONS, slab::Inline<N>>
{
    pub(in crate::depot) fn new() -> Self {
        let () = Self::VALID_PARTITIONS;
        let slots = <slab::Inline<N> as Storage>::Plane::<T, MAX, M>::inline::<PARTITIONS>();
        Self::from_slots(slots)
    }
}

impl<T, const MAX: u32, M: Mode, const PARTITIONS: usize, S> Drop for Core<T, MAX, M, PARTITIONS, S>
where
    S: slab::Storage,
{
    fn drop(&mut self) {
        if !mem::needs_drop::<T>() {
            return;
        }

        // SAFETY: the consumed core owns this initialized dense prefix,
        // including values whose interior borrow was deliberately forgotten.
        let dense = unsafe { self.slots.tail().get_unchecked(..self.len().get()) };
        for index in dense {
            let slot = unsafe {
                self.slots
                    .as_ref()
                    .get_unchecked(index.get().assume_init() as usize)
            };
            unsafe { slot.drop_value() };
        }
    }
}

impl<T, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize, S>
    Core<T, MAX, Exclusive<RECYCLE>, PARTITIONS, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    /// # Safety
    /// This owner's indexed slot is initialized for the returned shared loan.
    pub(in crate::depot) unsafe fn read(&self, index: links::Index) -> &T {
        unsafe { self.slots.as_ref().get_unchecked(index.get()).value() }
    }

    /// # Safety
    /// This exact initialized slot retains the exclusive owner loan.
    pub(in crate::depot) unsafe fn project(
        &self,
        index: links::Index,
    ) -> Entry<'_, T, MAX, Exclusive<RECYCLE>, PARTITIONS, S, true, false> {
        let slot = unsafe { self.slots.as_ref().get_unchecked(index.get()) };
        Entry { core: self, slot }
    }
}

mod sealed;
pub(in crate::depot) use sealed::Sealed;

impl<'a, T, const MAX: u32, M: Mode, const PARTITIONS: usize, S> Core<T, MAX, M, PARTITIONS, S>
where
    S: slab::Storage,
{
    pub(in crate::depot) fn free(
        &'a self,
    ) -> Option<Entry<'a, T, MAX, M, PARTITIONS, S, false, false>> {
        let raw = self.heads[0].get();
        if raw != NONE {
            // SAFETY: this current nonempty head belongs to this core.
            return Some(unsafe { self.head_at(&self.heads[0], raw) });
        }
        if PARTITIONS == 2 {
            let raw = self.heads[1].get();
            if raw != NONE {
                // SAFETY: this current nonempty head belongs to this core.
                return Some(unsafe { self.head_at(&self.heads[1], raw) });
            }
        }
        if !S::LAZY {
            return None;
        }
        let _ = const { key::Generation::<MAX>::MIN };
        let epoch: <M::Cycle as Policy>::Stored<MAX> = Default::default();
        let slot = crate::depot::raw::SlabSlot::free(epoch, NONE, NONE);
        slot.metadata.state.set(slab::State::Reserved);
        let slot = self.slots.push(slot)?;
        Some(Entry { core: self, slot })
    }

    /// # Safety
    /// Raw is this unchanged nonempty free head of the same core.
    pub(super) unsafe fn head_at(
        &'a self,
        head: &cell::Cell<u32>,
        raw: u32,
    ) -> Entry<'a, T, MAX, M, PARTITIONS, S, false, false> {
        // SAFETY: this retained nonempty head belongs to this core's free chain.
        let slot = unsafe { self.slots.as_ref().get_unchecked(raw as usize) };
        // SAFETY: free membership selects the Links union member.
        let next = unsafe { slot.links() }.next;
        if next != NONE {
            // SAFETY: the same chain owns this free successor; it becomes the head.
            unsafe {
                self.slots
                    .as_ref()
                    .get_unchecked(next as usize)
                    .set_prev(NONE)
            };
        }
        head.set(next);
        slot.metadata.state.set(slab::State::Reserved);
        Entry { core: self, slot }
    }

    pub(in crate::depot) fn in_range(
        &'a mut self,
        range: ops::Range<u32>,
    ) -> Option<Entry<'a, T, MAX, M, PARTITIONS, S, false, false>> {
        let cap = self.slots.capacity() as u32;
        if range == (0..cap) {
            return self.free();
        }
        if PARTITIONS == 2 {
            let split = cap.div_ceil(2);
            if range == (0..split) {
                let raw = self.heads[0].get();
                return if raw == NONE {
                    None
                } else {
                    // SAFETY: this current nonempty head belongs to this core.
                    Some(unsafe { self.head_at(&self.heads[0], raw) })
                };
            }
            if range == (split..cap) {
                let raw = self.heads[1].get();
                return if raw == NONE {
                    None
                } else {
                    // SAFETY: this current nonempty head belongs to this core.
                    Some(unsafe { self.head_at(&self.heads[1], raw) })
                };
            }
        }
        Free::find(self, range, None).map(Free::take)
    }

    pub(in crate::depot) fn at(
        &'a self,
        index: u32,
    ) -> Option<Entry<'a, T, MAX, M, PARTITIONS, S, false, false>> {
        if index >= self.slots.built() {
            return None;
        }
        // SAFETY: the exact core lookup admitted this initialized backing slot.
        unsafe { self.allocated(index) }
    }

    /// # Safety
    /// Index names an initialized backing slot in this retained owner.
    pub(in crate::depot) unsafe fn allocated(
        &'a self,
        index: u32,
    ) -> Option<Entry<'a, T, MAX, M, PARTITIONS, S, false, false>> {
        let slot = unsafe { self.slots.as_ref().get_unchecked(index as usize) };
        if slot.metadata.state.get() != slab::State::Free {
            return None;
        }
        // SAFETY: this first lookup proved the physical slot's free membership.
        let free = unsafe { Free::new(self, slot, index) };
        Some(free.take())
    }
}

impl<'a, T, const MAX: u32, M: Mode, const PARTITIONS: usize, S> Core<T, MAX, M, PARTITIONS, S>
where
    S: slab::Storage,
{
    pub(in crate::depot) fn is_full(&'a self) -> bool {
        self.slots.built() as usize >= self.slots.capacity()
            && self.heads.iter().all(|head| head.get() == NONE)
    }
}

pub trait Mode: Sealed {
    type Busy: Copy + Eq;
    type Cycle: Policy;
    const TAKEN: slab::State<Self::Busy, <Self::Cycle as Policy>::Retired>;
    const REENTRANT: bool;
}

pub struct Exclusive<const RECYCLE: bool = false>;

impl<const RECYCLE: bool> Mode for Exclusive<RECYCLE>
where
    cycle::Mode<RECYCLE>: Policy,
{
    type Busy = convert::Infallible;
    type Cycle = cycle::Mode<RECYCLE>;
    const TAKEN: slab::State<Self::Busy, <Self::Cycle as Policy>::Retired> = slab::State::Occupied;
    const REENTRANT: bool = false;
}

impl<const RECYCLE: bool> Sealed for Exclusive<RECYCLE> {}

pub struct Interior<const RECYCLE: bool = false>;

impl<const RECYCLE: bool> Mode for Interior<RECYCLE>
where
    cycle::Mode<RECYCLE>: Policy,
{
    type Busy = ();
    type Cycle = cycle::Mode<RECYCLE>;
    const TAKEN: slab::State<Self::Busy, <Self::Cycle as Policy>::Retired> = slab::State::Busy(());
    const REENTRANT: bool = true;
}

impl<const RECYCLE: bool> Sealed for Interior<RECYCLE> {}

/// The backing slot is allocated; payload occupancy remains dynamically checked.
pub struct Allocated;
