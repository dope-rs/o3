use crate::mem::Rejected;
use cycle::Policy;
use std::convert;

use crate::depot::arena::slab::{
    self, Plane, entries,
    key::{self, cycle},
    lookup,
};

pub(in crate::depot) struct Occupied<
    'a,
    T,
    const MAX: u32,
    M: entries::Mode,
    const PARTITIONS: usize,
    S = slab::Heap,
> where
    S: slab::Storage,
{
    pub(in crate::depot) core: &'a entries::Core<T, MAX, M, PARTITIONS, S>,
    pub(in crate::depot) slot: &'a slab::Slot<T, MAX, M>,
}

impl<'a, T, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize, S>
    Occupied<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    pub(in crate::depot) fn read(self) -> &'a T {
        // SAFETY: the admitted slot retains its exclusive owner's shared loan.
        unsafe { self.slot.value() }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, S>
    Occupied<'a, T, MAX, M, PARTITIONS, S>
where
    S: slab::Storage,
{
    pub(in crate::depot) fn try_at(
        core: &'a entries::Core<T, MAX, M, PARTITIONS, S>,
        index: u32,
    ) -> Result<
        Self,
        lookup::Error<<M as entries::Mode>::Busy, <<M as entries::Mode>::Cycle as Policy>::Retired>,
    > {
        let slots = &core.slots;
        if index >= slots.built() {
            return Err(if index as usize >= slots.capacity() {
                lookup::Error::Index {
                    index,
                    capacity: slots.count(),
                }
            } else {
                lookup::Error::Free { index }
            });
        }
        // SAFETY: this index is within the owner's initialized backing prefix.
        unsafe { Self::allocated(core, index) }
    }

    /// # Safety
    /// Index names an initialized backing slot in this retained owner.
    pub(in crate::depot) unsafe fn allocated(
        core: &'a entries::Core<T, MAX, M, PARTITIONS, S>,
        index: u32,
    ) -> Result<
        Self,
        lookup::Error<<M as entries::Mode>::Busy, <<M as entries::Mode>::Cycle as Policy>::Retired>,
    > {
        let slot = unsafe { core.slots.as_ref().get_unchecked(index as usize) };
        match slot.metadata.state.get() {
            slab::State::Occupied => Ok(Self { core, slot }),
            slab::State::Free => Err(lookup::Error::Free { index }),
            slab::State::Reserved => Err(lookup::Error::Reserved { index }),
            slab::State::Busy(borrow) => Err(lookup::Error::Busy { index, borrow }),
            slab::State::Retired(retired) => Err(lookup::Error::Retired { index, retired }),
        }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, S>
    Occupied<'a, T, MAX, M, PARTITIONS, S>
where
    S: slab::Storage,
{
    pub(in crate::depot) fn at(
        core: &'a entries::Core<T, MAX, M, PARTITIONS, S>,
        index: u32,
    ) -> Option<Self> {
        let slot = core.slots.get(index)?;
        if slot.metadata.state.get() != slab::State::Occupied {
            return None;
        }
        Some(Self { core, slot })
    }

    pub(in crate::depot) fn key(
        core: &'a entries::Core<T, MAX, M, PARTITIONS, S>,
        index: u32,
        epoch: key::Generation<MAX>,
    ) -> Option<Self> {
        let entry = Self::at(core, index)?;
        (entry.generation() == epoch).then_some(entry)
    }

    pub(in crate::depot) fn take(
        self,
    ) -> entries::Entry<'a, T, MAX, M, PARTITIONS, S, true, false> {
        if M::REENTRANT {
            self.slot.metadata.state.set(M::TAKEN);
        }
        entries::Entry {
            core: self.core,
            slot: self.slot,
        }
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, S>
    Occupied<'a, T, MAX, M, PARTITIONS, S>
where
    S: slab::Storage,
{
    pub(in crate::depot) fn try_key<Tag>(
        core: &'a entries::Core<T, MAX, M, PARTITIONS, S>,
        key: key::Handle<Tag, MAX>,
    ) -> Lookup<Self, Tag, MAX, M> {
        let slots = &core.slots;
        let Some(slot) = slots.get(key.index()) else {
            return Err(Rejected::new(
                key,
                key::Observation::Index {
                    capacity: slots.count(),
                },
            ));
        };
        let actual = <M::Cycle as Policy>::generation(slot.metadata.generation.get());
        slot.metadata
            .state
            .get()
            .classify(actual, key.generation())
            .map_err(|seen| Rejected::new(key, seen))?;
        Ok(Self { core, slot })
    }

    pub(in crate::depot) fn generation(&self) -> key::Generation<MAX> {
        <M::Cycle as Policy>::generation(self.slot.metadata.generation.get())
    }
}

impl<'a, T, const MAX: u32> Occupied<'a, T, MAX, entries::Exclusive<false>, 1> {
    /// # Safety
    /// The key's index belongs to this original eager allocation.
    pub(in crate::depot) unsafe fn try_bound<Tag>(
        core: &'a entries::Core<T, MAX, entries::Exclusive<false>, 1>,
        key: key::Handle<Tag, MAX>,
    ) -> Result<
        Self,
        (
            key::Handle<Tag, MAX>,
            key::Observation<MAX, convert::Infallible, (), convert::Infallible>,
        ),
    > {
        let slots = core.slots.as_ref();
        // SAFETY: the retained bound selects this eager owner's initialized extent.
        let slot = unsafe { slots.get_unchecked(key.index() as usize) };
        let actual = slot.metadata.generation.get();
        slot.metadata
            .state
            .get()
            .classify(actual, key.generation())
            .map_err(|seen| (key, seen))?;
        Ok(Self { core, slot })
    }
}

type Lookup<S, T, const MAX: u32, M> = Result<
    S,
    Rejected<
        key::Handle<T, MAX>,
        key::Observation<
            MAX,
            <M as entries::Mode>::Busy,
            <<M as entries::Mode>::Cycle as Policy>::Retired,
        >,
    >,
>;
