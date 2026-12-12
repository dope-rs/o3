use std::marker;

use crate::depot::{
    arena::slab::{
        self, Plane, entries,
        key::{self, cycle, cycle::Policy},
    },
    queue::links,
};

type Seen<'a, T, const MAX: u32, const RECYCLE: bool, L, const N: usize> = (
    slab::raw::Position<'a, T, MAX, entries::Exclusive<RECYCLE, L>, N>,
    Option<L>,
);

pub struct Parked<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    M: entries::Mode = entries::Exclusive<false, ()>,
    const N: usize = 1,
    const ROOT: bool = true,
> {
    entry: slab::raw::Entry<'a, T, MAX, M, N, slab::Heap, true, false>,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool>
    Parked<'a, T, Tag, MAX, M, N, ROOT>
{
    pub(in crate::depot::arena::slab) fn new(
        entry: slab::raw::Entry<'a, T, MAX, M, N, slab::Heap, true, false>,
    ) -> Self {
        Self {
            entry,
            tag: marker::PhantomData,
        }
    }

    pub fn get(&self) -> &T {
        self.entry.value()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.entry.value_mut()
    }

    pub fn remove(self) -> T {
        self.entry.remove()
    }

    pub fn discard(self) {
        self.entry.issue();
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq, const N: usize, const ROOT: bool>
    Parked<'a, T, Tag, MAX, entries::Exclusive<RECYCLE, L>, N, ROOT>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn into_mut(self) -> &'a mut T {
        self.entry.into_mut()
    }

    pub fn set(&mut self, mark: L) {
        self.entry.slot().metadata.state.set(slab::State::Busy(mark));
    }

    pub fn list(
        self,
    ) -> slab::raw::Occupied<'a, T, Tag, MAX, entries::Exclusive<RECYCLE, L>, N, ROOT> {
        self.entry.slot().metadata.state.set(slab::State::Occupied);
        slab::raw::Occupied::new(self.entry)
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq, const N: usize>
    Parked<'a, T, Tag, MAX, entries::Exclusive<RECYCLE, L>, N>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn from_live<P>(
        live: slab::raw::Live<'a, T, Tag, MAX, entries::Exclusive<RECYCLE, L>, N, P>,
    ) -> Self {
        Self::new(slab::raw::Occupied::from_live(live).entry)
    }

    pub(in crate::depot::arena::slab) fn seen(
        core: &'a slab::raw::Core<T, MAX, entries::Exclusive<RECYCLE, L>, N>,
        index: u32,
    ) -> Option<Seen<'a, T, MAX, RECYCLE, L, N>> {
        Self::sight(core, core.slots.get(index)?, index)
    }

    pub(in crate::depot::arena::slab) fn keyed(
        core: &'a slab::raw::Core<T, MAX, entries::Exclusive<RECYCLE, L>, N>,
        parts: key::Parts<MAX>,
    ) -> Option<Seen<'a, T, MAX, RECYCLE, L, N>> {
        let slot = core.slots.get(parts.index())?;
        if cycle::Mode::<RECYCLE>::generation(slot.metadata.generation.get()) != parts.generation()
        {
            return None;
        }
        Self::sight(core, slot, parts.index())
    }

    fn sight(
        core: &'a slab::raw::Core<T, MAX, entries::Exclusive<RECYCLE, L>, N>,
        slot: &slab::Slot<T, MAX, entries::Exclusive<RECYCLE, L>>,
        index: u32,
    ) -> Option<Seen<'a, T, MAX, RECYCLE, L, N>> {
        let state = slot.metadata.state.get();
        let mark = if let slab::State::Occupied = state {
            None
        } else {
            Some(state.busy()?)
        };
        let live = unsafe { slab::raw::Position::new(core, links::Index::new_raw(index)) };
        Some((live, mark))
    }
}

const _: () = {
    assert!(size_of::<Parked<'_, u64>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<Parked<'_, u64>>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<Parked<'_, u64, (), 1, entries::Exclusive<true, u8>>>()
            == size_of::<slab::raw::Occupied<'_, u64>>()
    );
};
