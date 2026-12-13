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
    position: slab::raw::Position<'a, T, MAX, M, PARTITIONS, S, false>,
    slot: &'a slab::Slot<T, MAX, M>,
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
        slot: &'a slab::Slot<T, MAX, M>,
    ) -> Self {
        Self {
            position: unsafe { slab::raw::Position::new(core, index) },
            slot,
        }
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
            let Some(mut index) = links::Index::decode(head.get()) else {
                continue;
            };
            if index.raw() == excluded {
                // SAFETY: the free head belongs to this core, and its Links own the successor.
                let next = unsafe { core.slots.as_ref().get_unchecked(index.get()).links().next };
                let Some(next) = links::Index::decode(next) else {
                    continue;
                };
                index = next;
            }
            // SAFETY: this exclusive loan retains the head or its free successor.
            let position = unsafe { slab::raw::Position::new(core, index) };
            return Some(Self {
                slot: position.slot(),
                position,
            });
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
                return Some(unsafe { Self::new(core, links::Index::new_raw(index), slot) });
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
        let position = unsafe { slab::raw::Position::new(core, index) };
        let slot = position.slot();
        let next = unsafe { slot.links() }.next;
        head.set(next);
        unsafe { Self { position, slot }.reserve(next, links::Index::END) }
    }

    pub(in crate::depot::arena::slab) fn take(
        self,
    ) -> slab::raw::Entry<'a, T, MAX, M, PARTITIONS, S, false, false> {
        let crate::depot::raw::SlabLinks { next, prev } = unsafe { self.slot.links() };
        let core = self.position.core();
        if prev == links::Index::END {
            core.partition(self.position.index().raw()).set(next);
        } else {
            // SAFETY: the free slot retains its reciprocal predecessor in this plane.
            unsafe {
                core.slots
                    .as_ref()
                    .get_unchecked(prev as usize)
                    .set_next(next)
            };
        }
        unsafe { self.reserve(next, prev) }
    }

    unsafe fn reserve(
        self,
        next: u32,
        prev: u32,
    ) -> slab::raw::Entry<'a, T, MAX, M, PARTITIONS, S, false, false> {
        if next != links::Index::END {
            // SAFETY: the free slot retains its reciprocal successor in this plane.
            let slots = self.position.core().slots.as_ref();
            unsafe { slots.get_unchecked(next as usize).set_prev(prev) };
        }
        self.slot.metadata.state.set(slab::State::Reserved);
        slab::raw::Entry {
            position: self.position,
        }
    }
}
