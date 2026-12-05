use std::ops;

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
    core: &'a entries::Core<T, MAX, M, PARTITIONS, S>,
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
        core: &'a entries::Core<T, MAX, M, PARTITIONS, S>,
        index: u32,
    ) -> Self {
        Self {
            core,
            index: unsafe { links::Index::new_raw(index) },
        }
    }

    /// Selects an existing free member without reserving it; the exclusive loan
    /// keeps that membership stable until the caller consumes this proof.
    pub(in crate::depot::arena::slab) fn in_range(
        core: &'a mut entries::Core<T, MAX, M, PARTITIONS, S>,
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
        let core: &'a entries::Core<T, MAX, M, PARTITIONS, S> = core;
        for head in core.heads.iter().take(groups.end).skip(groups.start) {
            let mut index = head.get();
            if index == entries::NONE {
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
                if index == entries::NONE {
                    continue;
                }
            }
            // SAFETY: this exclusive loan retains the head or its free successor.
            return Some(unsafe { Self::new(core, index) });
        }
        None
    }

    pub(in crate::depot::arena::slab) fn find(
        core: &'a mut entries::Core<T, MAX, M, PARTITIONS, S>,
        range: ops::Range<u32>,
        excluded: Option<u32>,
    ) -> Option<Self> {
        let core: &'a entries::Core<T, MAX, M, PARTITIONS, S> = core;
        let slots = core.slots.as_ref();
        let start = range.start as usize;
        let end = (range.end as usize).min(slots.len());
        for (offset, slot) in slots.get(start..end)?.iter().enumerate() {
            let index = (start + offset) as u32;
            if excluded != Some(index) && slot.metadata.state.get() == slab::State::Free {
                // SAFETY: the exclusive core loan retains the observed free member.
                return Some(unsafe { Self::new(core, index) });
            }
        }
        None
    }

    pub(in crate::depot::arena::slab) fn take(
        self,
    ) -> slab::raw::Entry<'a, T, MAX, M, PARTITIONS, S, false, false> {
        let view = self.core.slots.as_ref();
        // SAFETY: Free retains this initialized slot and its active Links member.
        let slot = unsafe { view.get_unchecked(self.index.get()) };
        let crate::depot::raw::SlabLinks { next, prev } = unsafe { slot.links() };
        if prev == entries::NONE {
            self.core.partition(self.index.raw()).set(next);
        } else {
            // SAFETY: this retained free entry proves its predecessor's bounds and state.
            unsafe { view.get_unchecked(prev as usize).set_next(next) };
        }
        if next != entries::NONE {
            // SAFETY: the same free membership retains its reciprocal successor.
            unsafe { view.get_unchecked(next as usize).set_prev(prev) };
        }
        slot.metadata.state.set(slab::State::Reserved);
        // SAFETY: removing this free position established the exclusive reservation.
        unsafe { slab::raw::Entry::new(self.core, self.index) }
    }
}
