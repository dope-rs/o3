use std::{convert::Infallible, mem};

use crate::{
    base::num::Step,
    depot::{
        self,
        arena::slab::{
            self, Plane, entries, external,
            external::errors,
            key::{self, cycle, cycle::Policy},
            lookup,
        },
        capacity::Physical,
        index::Initialized,
        queue::links,
    },
    mem::Rejected,
};

mod free;

pub(in crate::depot::arena::slab) use free::Free;

/// One initialized physical position in its original slab and phase.
pub struct Position<
    'a,
    T,
    const MAX: u32,
    M: entries::Mode,
    const N: usize,
    S: slab::Storage = slab::Heap,
    const LIVE: bool = true,
> {
    core: &'a slab::raw::Core<T, MAX, M, N, S>,
    index: links::Index,
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage, const LIVE: bool>
    Position<'a, T, MAX, M, N, S, LIVE>
{
    /// # Safety
    /// The index selects an initialized slot in this core, in the specified phase.
    pub(in crate::depot::arena::slab) unsafe fn new(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        index: links::Index,
    ) -> Self {
        Self { core, index }
    }

    pub(in crate::depot) fn core(&self) -> &'a slab::raw::Core<T, MAX, M, N, S> {
        self.core
    }

    pub(in crate::depot) fn index(&self) -> links::Index {
        self.index
    }

    pub(in crate::depot::arena::slab) fn recover<const ISSUED: bool>(
        entry: slab::raw::Entry<'a, T, MAX, M, N, S, LIVE, ISSUED>,
    ) -> Self {
        let position = Self {
            core: entry.core(),
            index: entry.index(),
        };
        mem::forget(entry);
        position
    }

    pub(in crate::depot::arena::slab) fn slot(&self) -> &'a slab::Slot<T, MAX, M> {
        // SAFETY: this initialized position belongs to the retained nonmoving plane.
        unsafe { self.core.header(self.index.raw()) }
    }

    pub(in crate::depot) fn generation(&self) -> key::Generation<MAX> {
        <M::Cycle as Policy>::generation(self.slot().metadata.generation.get())
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize, S: slab::Storage>
    Position<'a, T, MAX, M, N, S>
{
    pub(in crate::depot::arena::slab) fn take(
        self,
    ) -> slab::raw::Entry<'a, T, MAX, M, N, S, true, false> {
        if M::REENTRANT {
            self.slot().metadata.state.set(M::TAKEN);
        }
        slab::raw::Entry { position: self }
    }

    pub(in crate::depot) fn try_at(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        index: u32,
    ) -> Result<Self, lookup::Error<M::Busy, <M::Cycle as Policy>::Retired>> {
        let slots = &core.slots;
        let Some(slot) = slots.get(index) else {
            let capacity = slots.count();
            return Err(if index >= capacity.raw() {
                lookup::Error::Index { index, capacity }
            } else {
                lookup::Error::Free { index }
            });
        };
        slot.metadata.state.get().admit(index)?;
        Ok(unsafe { Self::new(core, links::Index::new_raw(index)) })
    }

    pub(in crate::depot) fn key(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        parts: key::Parts<MAX>,
    ) -> Option<Self> {
        let live = Self::try_at(core, parts.index()).ok()?;
        (live.generation() == parts.generation()).then_some(live)
    }

    pub(in crate::depot) fn try_key<Tag, I: depot::raw::Compact>(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        key: key::Handle<Tag, MAX, I>,
    ) -> slab::Lookup<Self, Tag, MAX, M, I> {
        let parts = key::Parts::from(key);
        let Some(slot) = core.slots.get(parts.index()) else {
            return Err(Rejected::new(
                key,
                key::Observation::Index {
                    capacity: core.slots.count(),
                },
            ));
        };
        // SAFETY: this lookup retained the exact key's initialized physical header.
        unsafe { Self::observe(core, parts, slot) }.map_err(|seen| Rejected::new(key, seen))
    }

    /// # Safety
    /// The key's index belongs to this core's initialized backing.
    pub(super) unsafe fn try_bound<C>(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        parts: key::Parts<MAX>,
    ) -> Result<Self, Observed<MAX, M, C>> {
        let slot = unsafe { core.header(parts.index()) };
        unsafe { Self::observe(core, parts, slot) }
    }

    unsafe fn observe<C>(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        parts: key::Parts<MAX>,
        slot: &slab::Slot<T, MAX, M>,
    ) -> Result<Self, Observed<MAX, M, C>> {
        let actual = <M::Cycle as Policy>::generation(slot.metadata.generation.get());
        slot.metadata
            .state
            .get()
            .classify(actual, parts.generation())?;
        Ok(unsafe { Self::new(core, links::Index::new_raw(parts.index())) })
    }
}

impl<'a, T, const MAX: u32, const RECYCLE: bool, L: Copy + Eq, const N: usize, S: slab::Storage>
    Position<'a, T, MAX, entries::Exclusive<RECYCLE, L>, N, S>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn read(self) -> &'a T {
        // SAFETY: the observed slot retains its exclusive owner's shared loan.
        unsafe { self.slot().value() }
    }

    pub(in crate::depot) fn mark(&self) -> Option<L> {
        self.slot().metadata.state.get().busy()
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize> From<Position<'a, T, MAX, M, N>>
    for *mut T
{
    fn from(position: Position<'a, T, MAX, M, N>) -> Self {
        // SAFETY: this admitted slot retains initialized storage; no reference is issued.
        unsafe { position.slot().value_ptr() }
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, M: entries::Mode, P>
    From<depot::raw::Proof<(&'a slab::Store<T, Tag, MAX, N, M>, links::Index), Initialized<P>>>
    for Position<'a, T, MAX, M, N>
{
    fn from(
        live: depot::raw::Proof<(&'a slab::Store<T, Tag, MAX, N, M>, links::Index), Initialized<P>>,
    ) -> Self {
        let (owner, index) = live.into_inner();
        // SAFETY: the proof selects an initialized position in this owner.
        unsafe { Self::new(&owner.core, index) }
    }
}

// SAFETY: an initialized proof selects exactly this store's live slot under its original loan.
unsafe impl<T, Tag, const MAX: u32, const N: usize, M: entries::Mode, P>
    depot::raw::Project<links::Index, P> for &slab::Store<T, Tag, MAX, N, M>
{
    type Output = *mut T;

    fn project(live: depot::raw::Proof<(Self, links::Index), Initialized<P>>) -> Self::Output {
        Position::from(live).into()
    }
}

impl<'a, T, Tag, const MAX: u32>
    TryFrom<depot::raw::Proof<(&'a slab::Store<T, Tag, MAX>, key::Handle<Tag, MAX>), Physical>>
    for Position<'a, T, MAX, entries::Exclusive, 1>
{
    type Error = (
        key::Handle<Tag, MAX>,
        Observed<MAX, entries::Exclusive, Infallible>,
    );

    fn try_from(
        proof: depot::raw::Proof<(&'a slab::Store<T, Tag, MAX>, key::Handle<Tag, MAX>), Physical>,
    ) -> Result<Self, Self::Error> {
        let (owner, key) = proof.into_inner();
        // SAFETY: this eager store owns the retained key's physical header.
        unsafe { Self::try_bound(&owner.core, key.parts()) }.map_err(|seen| (key, seen))
    }
}

impl<T, G: Step, M: entries::Mode<Cycle = cycle::Mode<true>>, const N: usize, S: slab::Storage>
    Position<'_, external::Stamped<T, G>, 1, M, N, S>
{
    pub(in crate::depot::arena::slab) fn stamped<Tag>(
        key: external::Key<G, Tag>,
        result: Result<Self, lookup::Error<M::Busy, Infallible>>,
    ) -> Result<Self, errors::Lookup<G, Tag, M::Busy>> {
        let live = result.map_err(|cause| errors::Lookup::Physical { key, cause })?;
        // SAFETY: this occupied observation precedes the sealed, non-reentrant comparison.
        let actual = unsafe { live.slot().value() }.generation;
        if key.generation() == actual {
            Ok(live)
        } else {
            Err(errors::Lookup::Generation { key, actual })
        }
    }
}

type Observed<const MAX: u32, M, C> = key::Observation<
    MAX,
    <M as entries::Mode>::Busy,
    <<M as entries::Mode>::Cycle as Policy>::Retired,
    C,
>;
