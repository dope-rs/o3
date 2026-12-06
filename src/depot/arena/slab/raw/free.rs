use std::{cell, ops};

use crate::depot::{
    arena::slab::{self, Plane, entries},
    queue::links,
};

pub(in crate::depot::arena::slab) struct Free<
    'a,
    T,
    const MAX: u32,
    M: entries::Mode,
    const PARTITIONS: usize,
    S = slab::Heap,
> where
    S: slab::Storage,
{
    core: &'a slab::raw::Core<T, MAX, M, PARTITIONS, S>,
    index: links::Index,
}

impl<'a, T, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, S>
    Free<'a, T, MAX, M, PARTITIONS, S>
where
    S: slab::Storage,
{
    /// # Safety
    /// The index selects this core's free entry, with reciprocal free neighbors.
    pub(in crate::depot::arena::slab) unsafe fn new(
        core: &'a slab::raw::Core<T, MAX, M, PARTITIONS, S>,
        index: links::Index,
    ) -> Self {
        Self { core, index }
    }

    /// Selects an existing free member without reserving it; the exclusive loan
    /// keeps that membership stable until the caller consumes this proof.
    pub(in crate::depot::arena::slab) fn in_range(
        core: &'a mut slab::raw::Core<T, MAX, M, PARTITIONS, S>,
        mut range: ops::Range<u32>,
        excluded: u32,
    ) -> Option<Self> {
        let cap = core.slots.count().raw();
        range.end = range.end.min(cap);
        let split = cap.div_ceil(2);
        let groups = if range == (0..cap) {
            0..PARTITIONS
        } else if PARTITIONS == 2 && range == (0..split) {
            0..1
        } else if PARTITIONS == 2 && range == (split..cap) {
            1..2
        } else {
            return Self::find(core, range, Some(excluded));
        };
        for head in core.heads.iter().take(groups.end).skip(groups.start) {
            let mut index = head.get();
            if index == links::Index::END {
                continue;
            }
            if index == excluded {
                // SAFETY: the free head belongs to this core, and its Links own the successor.
                index = unsafe {
                    core.slots
                        .as_ref()
                        .get_unchecked(index as usize)
                        .links()
                        .next
                };
                if index == links::Index::END {
                    continue;
                }
            }
            // SAFETY: this exclusive loan retains the head or its free successor.
            return Some(unsafe { Self::new(core, links::Index::new_raw(index)) });
        }
        None
    }

    pub(in crate::depot::arena::slab) fn find(
        core: &'a mut slab::raw::Core<T, MAX, M, PARTITIONS, S>,
        range: ops::Range<u32>,
        excluded: Option<u32>,
    ) -> Option<Self> {
        let slots = core.slots.as_ref();
        let start = range.start as usize;
        let end = (range.end as usize).min(slots.len());
        for (offset, slot) in slots.get(start..end)?.iter().enumerate() {
            let index = (start + offset) as u32;
            if excluded != Some(index) && slot.metadata.state.get() == slab::State::Free {
                // SAFETY: the exclusive core loan retains the observed free member.
                return Some(unsafe { Self::new(core, links::Index::new_raw(index)) });
            }
        }
        None
    }

    /// # Safety
    /// The index is this core's unchanged free head.
    pub(in crate::depot::arena::slab) unsafe fn take_head(
        core: &'a slab::raw::Core<T, MAX, M, PARTITIONS, S>,
        head: &cell::Cell<u32>,
        index: links::Index,
    ) -> slab::raw::Entry<'a, T, MAX, M, PARTITIONS, S, false, false> {
        // SAFETY: this nonempty head names a free slot in the retained chain.
        let slot = unsafe { core.slots.as_ref().get_unchecked(index.get()) };
        let next = unsafe { slot.links() }.next;
        head.set(next);
        unsafe { Self { core, index }.reserve(slot, next, links::Index::END) }
    }

    /// # Safety
    /// The slot at index is free in this core, with its reciprocal links intact.
    pub(in crate::depot::arena::slab) unsafe fn unlink(
        self,
        slot: &slab::Slot<T, MAX, M>,
    ) -> slab::raw::Entry<'a, T, MAX, M, PARTITIONS, S, false, false> {
        let crate::depot::raw::SlabLinks { next, prev } = unsafe { slot.links() };
        if prev == links::Index::END {
            self.core.partition(self.index.raw()).set(next);
        } else {
            // SAFETY: the free slot retains its reciprocal predecessor in this plane.
            let slots = self.core.slots.as_ref();
            unsafe { slots.get_unchecked(prev as usize).set_next(next) };
        }
        unsafe { self.reserve(slot, next, prev) }
    }

    unsafe fn reserve(
        self,
        slot: &slab::Slot<T, MAX, M>,
        next: u32,
        prev: u32,
    ) -> slab::raw::Entry<'a, T, MAX, M, PARTITIONS, S, false, false> {
        if next != links::Index::END {
            // SAFETY: the free slot retains its reciprocal successor in this plane.
            let slots = self.core.slots.as_ref();
            unsafe { slots.get_unchecked(next as usize).set_prev(prev) };
        }
        slot.metadata.state.set(slab::State::Reserved);
        // SAFETY: this physical slot is reserved and detached from both neighbors.
        unsafe { slab::raw::Entry::new(self.core, self.index) }
    }

    pub(in crate::depot::arena::slab) fn take(
        self,
    ) -> slab::raw::Entry<'a, T, MAX, M, PARTITIONS, S, false, false> {
        // SAFETY: Free retains the initialized slot and its reciprocal links.
        let slot = unsafe { self.core.slots.as_ref().get_unchecked(self.index.get()) };
        unsafe { self.unlink(slot) }
    }
}
