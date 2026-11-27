use cycle::Policy;
use std::mem;

use super::Busy;

use crate::depot::{
    arena::slab::{
        self, entries,
        key::{self, cycle},
        storage::{self, Plane},
    },
    index::Initialized,
    queue::links,
};

impl<'a, T, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize, P, S>
    Busy<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS, P, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: storage::Storage,
{
    pub(in crate::depot) fn withdraw(
        self,
    ) -> (
        entries::Issued<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS, P, S>,
        T,
    ) {
        // SAFETY: this Exclusive guard owns the initialized slot's sole take authority.
        // Its loan passes to Pending; Exclusive's Drop does not access the slot.
        let value = unsafe { self.slot.take_value() };
        let pending = self.detach();
        pending.slot.metadata.state.set(slab::State::Reserved);
        (pending.issue(), value)
    }

    pub(in crate::depot) fn project<Q>(
        live: crate::depot::raw::Proof<(&Self, links::Index), Initialized<Q>>,
    ) -> (key::Generation<MAX>, &T) {
        let slots = live.source().core.slots.as_ref();
        // SAFETY: Live retains an initialized slot in this exact core and a shared
        // reborrow of the root guard's exclusive loan through the returned reference.
        let slot = unsafe { slots.get_unchecked(live.key().get()) };
        (
            <cycle::Mode<RECYCLE> as Policy>::generation(slot.metadata.generation.get()),
            unsafe { slot.value() },
        )
    }

    pub(in crate::depot) fn into_mut(self) -> &'a mut T {
        // SAFETY: consuming this Exclusive guard transfers its original exclusive
        // loan of the initialized slot; Exclusive's Drop does not access the slot.
        unsafe { &mut *self.slot.value_ptr() }
    }

    pub(in crate::depot) fn replace(&mut self, next: key::Generation<MAX>, value: T) -> T {
        let prior = mem::replace(self.value_mut(), value);
        self.slot
            .metadata
            .generation
            .set(<cycle::Mode<RECYCLE> as Policy>::stored(next));
        prior
    }
}

impl<T, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, P, S> crate::mem::Return
    for Busy<'_, T, MAX, M, PARTITIONS, P, S>
where
    S: storage::Storage,
{
    type Item = ();

    fn return_item(self, (): ()) {
        self.discard();
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool>
    slab::Borrowed<entries::Busy<'a, T, MAX, entries::Interior<RECYCLE>>, Tag>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn value(&self) -> &T {
        self.entry.value()
    }

    pub fn value_mut(&mut self) -> &mut T {
        self.entry.value_mut()
    }
}
