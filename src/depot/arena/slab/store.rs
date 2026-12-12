use crate::{
    depot::{
        arena::slab::{self, Plane, Vacancy, entries, key, key::cycle},
        capacity,
        queue::links,
    },
};
use std::marker;

/// Heap slots with bounded, non-wrapping generations and type-selected access.
pub struct Store<
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    const PARTITIONS: usize = 1,
    M: entries::Mode = entries::Exclusive,
> {
    pub(in crate::depot::arena::slab) core: slab::raw::Core<T, MAX, M, PARTITIONS>,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<T, Tag, const MAX: u32, M: entries::Mode> Store<T, Tag, MAX, 1, M> {
    pub fn next(&self) -> Option<links::Index> {
        links::Index::decode(self.core.heads[0].get())
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq, const N: usize>
    Store<T, Tag, MAX, N, entries::Exclusive<RECYCLE, L>>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    pub fn lodged(&self, index: u32) -> Option<slab::Lodged<&T, &T, L>> {
        Some(match slab::raw::Parked::<T, Tag, MAX, _, N>::seen(&self.core, index)? {
            (live, None) => slab::Lodged::Occupied(live.read()),
            (live, Some(mark)) => slab::Lodged::Parked(live.read(), mark),
        })
    }

    /// Borrows the current value at a physical slot through the owner's shared loan.
    /// Checks occupancy without matching a generation.
    pub fn value_at(&self, index: u32) -> Option<&T> {
        slab::raw::Position::<T, MAX, _, N>::value_at(self, index)
    }
}

impl<T, Tag, const MAX: u32, const N: usize, M: entries::Mode> Store<T, Tag, MAX, N, M> {
    /// Reserves every slot and dense index entry transactionally.
    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: slab::raw::Core::try_new(cap)?,
            tag: marker::PhantomData,
        })
    }

    pub fn capacity(&self) -> usize {
        self.core.slots.capacity()
    }

    /// Nonretired slots, including occupied slots and unpublished reservations.
    pub fn remaining(&self) -> capacity::Count {
        self.core.slots.remaining()
    }

    pub fn len(&self) -> capacity::Count {
        self.core.live.get()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == capacity::Count::EMPTY
    }

    pub fn is_full(&self) -> bool {
        self.core.is_full()
    }

    /// Checks temporary or permanent admission without reserving a slot.
    pub fn try_ready(&self) -> Result<(), Vacancy> {
        if self.core.is_full() {
            Err(self.core.slots.refusal())
        } else {
            Ok(())
        }
    }
}

impl<T, Tag, const MAX: u32, const PARTITIONS: usize> Store<T, Tag, MAX, PARTITIONS> {
    pub fn insert(&mut self, value: T) -> Result<key::Handle<Tag, MAX>, T> {
        let Some(pending) = self.core.free() else {
            return Err(value);
        };
        Ok(slab::raw::Vacant::<_, Tag, MAX, _, PARTITIONS>::new(pending).insert(value))
    }

    /// Borrows occupied values in physical slot order from this exact shared owner.
    pub fn values(&self) -> impl Iterator<Item = &T> {
        slab::raw::Position::values(self)
    }

    pub fn try_position(
        &self,
        key: key::Handle<Tag, MAX>,
    ) -> slab::Lookup<
        slab::raw::Position<'_, T, MAX, entries::Exclusive, PARTITIONS>,
        Tag,
        MAX,
        entries::Exclusive,
    > {
        slab::raw::Position::try_key(&self.core, key)
    }

    pub fn remove(&mut self, key: key::Handle<Tag, MAX>) -> Option<T> {
        let entry = slab::raw::Position::key(&self.core, key.parts())?;
        Some(entry.take().remove())
    }
}

impl<'a, T, Tag, const MAX: u32> Store<T, Tag, MAX> {
    /// Borrows each usable physical slot once, retaining disjoint entry proofs.
    pub fn entries(&'a mut self) -> impl Iterator<Item = slab::Entry<'a, T, Tag, MAX>> {
        self.core.entries()
    }
}

impl<'a, T, Tag, const MAX: u32> Store<T, Tag, MAX, 1, entries::Interior> {
    pub fn entry(
        &'a self,
        parts: key::Parts<MAX>,
    ) -> Option<slab::raw::Occupied<'a, T, Tag, MAX, entries::Interior>> {
        let entry = slab::raw::Position::key(&self.core, parts)?;
        Some(slab::raw::Occupied::new(entry.take()))
    }
}
