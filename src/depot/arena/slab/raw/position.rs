use std::convert::Infallible;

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

    pub(in crate::depot::arena::slab) fn slot(&self) -> &'a slab::Slot<T, MAX, M> {
        // SAFETY: this initialized position belongs to the retained nonmoving plane.
        unsafe { self.core.slots.as_ref().get_unchecked(self.index.get()) }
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
        // SAFETY: this index is in the initialized backing prefix.
        unsafe { Self::allocated(core, index) }
    }

    /// # Safety
    /// Index names an initialized backing slot in this retained owner.
    pub(in crate::depot) unsafe fn allocated(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        index: u32,
    ) -> Result<Self, lookup::Error<M::Busy, <M::Cycle as Policy>::Retired>> {
        let slot = unsafe { core.slots.as_ref().get_unchecked(index as usize) };
        match slot.metadata.state.get() {
            slab::State::Occupied => Ok(unsafe { Self::new(core, links::Index::new_raw(index)) }),
            slab::State::Free => Err(lookup::Error::Free { index }),
            slab::State::Reserved => Err(lookup::Error::Reserved { index }),
            slab::State::Busy(borrow) => Err(lookup::Error::Busy { index, borrow }),
            slab::State::Retired(retired) => Err(lookup::Error::Retired { index, retired }),
        }
    }

    pub(in crate::depot) fn at(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        index: u32,
    ) -> Option<Self> {
        let slot = core.slots.get(index)?;
        if slot.metadata.state.get() != slab::State::Occupied {
            return None;
        }
        // SAFETY: the original plane and state admitted this physical index.
        Some(unsafe { Self::new(core, links::Index::new_raw(index)) })
    }

    pub(in crate::depot) fn key(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        index: u32,
        epoch: key::Generation<MAX>,
    ) -> Option<Self> {
        let live = Self::at(core, index)?;
        (live.generation() == epoch).then_some(live)
    }

    pub(in crate::depot) fn try_key<Tag>(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        key: key::Handle<Tag, MAX>,
    ) -> slab::Lookup<Self, Tag, MAX, M> {
        if key.index() >= core.slots.built() {
            return Err(Rejected::new(
                key,
                key::Observation::Index {
                    capacity: core.slots.count(),
                },
            ));
        }
        // SAFETY: this lookup retained the exact key's initialized physical header.
        unsafe { Self::try_bound(core, key) }.map_err(|(key, seen)| Rejected::new(key, seen))
    }

    /// # Safety
    /// The key's physical position belongs to this core's initialized backing.
    pub(in crate::depot) unsafe fn try_bound<Tag, C>(
        core: &'a slab::raw::Core<T, MAX, M, N, S>,
        key: key::Handle<Tag, MAX>,
    ) -> Result<Self, BoundError<Tag, MAX, M, C>> {
        let index = key.index();
        let slot = unsafe { core.slots.as_ref().get_unchecked(index as usize) };
        let actual = <M::Cycle as Policy>::generation(slot.metadata.generation.get());
        slot.metadata
            .state
            .get()
            .classify(actual, key.generation())
            .map_err(|seen| (key, seen))?;
        Ok(unsafe { Self::new(core, links::Index::new_raw(index)) })
    }
}

impl<'a, T, const MAX: u32, const RECYCLE: bool, const N: usize, S: slab::Storage>
    Position<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn read(self) -> &'a T {
        // SAFETY: the observed slot retains its exclusive owner's shared loan.
        unsafe { self.slot().value() }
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
        Self {
            core: &owner.core,
            index,
        }
    }
}

// SAFETY: an initialized proof selects exactly this store's live slot under its original loan.
unsafe impl<T, Tag, const MAX: u32, const N: usize, M: entries::Mode, P>
    depot::raw::Project<links::Index, P> for &slab::Store<T, Tag, MAX, N, M>
{
    type Output = *mut T;

    unsafe fn project(self, index: links::Index) -> Self::Output {
        Position {
            core: &self.core,
            index,
        }
        .into()
    }
}

impl<'a, T, Tag, const MAX: u32>
    TryFrom<depot::raw::Proof<(&'a slab::Store<T, Tag, MAX>, key::Handle<Tag, MAX>), Physical>>
    for Position<'a, T, MAX, entries::Exclusive, 1>
{
    type Error = BoundError<Tag, MAX, entries::Exclusive, Infallible>;

    fn try_from(
        proof: depot::raw::Proof<(&'a slab::Store<T, Tag, MAX>, key::Handle<Tag, MAX>), Physical>,
    ) -> Result<Self, Self::Error> {
        let (owner, key) = proof.into_inner();
        // SAFETY: this eager store owns the retained key's physical header.
        unsafe { Self::try_bound(&owner.core, key) }
    }
}

impl<'a, T, const MAX: u32, const N: usize> Position<'a, T, MAX, entries::Exclusive, N> {
    pub(in crate::depot::arena::slab) fn values<Tag>(
        owner: &'a slab::Store<T, Tag, MAX, N>,
    ) -> impl Iterator<Item = &'a T> {
        // SAFETY: the shared owner loan retains every occupied value through the iteration.
        owner
            .core
            .slots
            .as_ref()
            .iter()
            .filter_map(|slot| unsafe { slot.occupied() })
    }

    pub(in crate::depot::arena::slab) fn value_at<Tag>(
        owner: &'a slab::Store<T, Tag, MAX, N>,
        index: u32,
    ) -> Option<&'a T> {
        // SAFETY: the shared owner loan retains this physical slot's value when occupied.
        unsafe { owner.core.slots.get(index)?.occupied() }
    }
}

impl<'a, T, G: Step, M: entries::Mode<Cycle = cycle::Mode<true>>, const N: usize, S: slab::Storage>
    Position<'a, external::Stamped<T, G>, 1, M, N, S>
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
type BoundError<Tag, const MAX: u32, M, C> = (key::Handle<Tag, MAX>, Observed<MAX, M, C>);
