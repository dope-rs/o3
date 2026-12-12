use std::{marker, mem::MaybeUninit};

use crate::{
    base::num,
    depot::{
        self,
        arena::slab::{
            self, Plane, entries, external,
            external::{errors, shared},
            key::cycle,
            lookup,
        },
        capacity,
        index::Initialized,
        queue::links,
    },
};

type Allocated<'a, T, G, Tag> =
    depot::raw::Proof<(&'a shared::Storage<T, G, Tag>, u32), Initialized<entries::Allocated>>;
type Position<'a, T, G, M, const N: usize> =
    slab::raw::Position<'a, external::Stamped<T, G>, 1, M, N>;
type Miss<M> = lookup::Error<
    <M as entries::Mode>::Busy,
    <<M as entries::Mode>::Cycle as cycle::Policy>::Retired,
>;

/// A physical reservation with one issued logical identity.
pub struct Vacant<
    'a,
    T,
    G: num::Step,
    Tag = (),
    M: entries::Mode = entries::Exclusive<true>,
    const N: usize = 1,
> {
    pub(in crate::depot::arena::slab::external) entry:
        external::Entry<'a, T, G, M, N, false, false>,
    generation: G,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, G: num::Step, Tag, M: entries::Mode, const N: usize> Vacant<'a, T, G, Tag, M, N> {
    pub(in crate::depot::arena::slab::external) fn new(
        entry: external::Entry<'a, T, G, M, N, false, false>,
        epoch: G,
    ) -> Self {
        Self {
            entry,
            generation: epoch,
            tag: marker::PhantomData,
        }
    }

    pub fn key(&self) -> external::Key<G, Tag> {
        external::Key::new(self.entry.index().raw(), self.generation)
    }

    pub fn stage(self, value: T) -> Occupied<'a, T, G, Tag, M, N, true> {
        Occupied::new(self.entry.install(external::Stamped {
            generation: self.generation,
            value,
        }))
    }
}

impl<T, G: num::Step, Tag, const N: usize> Vacant<'_, T, G, Tag, entries::Exclusive<true>, N> {
    pub fn uninit(&mut self) -> &mut MaybeUninit<T> {
        external::raw::fields(self.entry.uninit()).0
    }

    pub fn commit(self, value: T) {
        self.stage(value).publish();
    }

    pub fn index(&self) -> links::Index {
        self.entry.index()
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize>
    From<depot::raw::Proof<Vacant<'a, T, G, Tag, entries::Exclusive<true>, N>, Initialized<T>>>
    for Occupied<'a, T, G, Tag, entries::Exclusive<true>, N>
{
    fn from(
        proof: depot::raw::Proof<
            Vacant<'a, T, G, Tag, entries::Exclusive<true>, N>,
            Initialized<T>,
        >,
    ) -> Self {
        let mut slot = proof.into_inner();
        external::raw::fields(slot.entry.uninit())
            .1
            .write(slot.generation);
        // SAFETY: the proof transfers the full original value and the stamp has its issued generation.
        Self::new(unsafe { slot.entry.publish() })
    }
}

impl<'a, T, G: num::Step, Tag> Vacant<'a, T, G, Tag, entries::Interior<true>> {
    pub fn allocated(proof: Allocated<'a, T, G, Tag>) -> Result<Self, slab::Vacancy> {
        let (owner, index) = proof.into_inner();
        let epoch = owner.next.get().ok_or(slab::Vacancy::IdentityExhausted)?;
        // SAFETY: the input retains this exact allocated slot. Occupancy is checked by allocated.
        let entry = unsafe { owner.core.allocated(index) }.ok_or(slab::Vacancy::Full)?;
        owner.next.set(epoch.next());
        Ok(Self::new(entry, epoch))
    }

    pub fn insert(self, value: T) -> external::Key<G, Tag> {
        let key = self.key();
        self.stage(value).publish();
        key
    }
}

/// An initialized slot. Dropping an unpublished stage destroys its value and returns its slot.
pub struct Occupied<
    'a,
    T,
    G: num::Step,
    Tag = (),
    M: entries::Mode = entries::Exclusive<true>,
    const N: usize = 1,
    const STAGED: bool = false,
> {
    pub(in crate::depot::arena::slab::external) entry:
        external::Entry<'a, T, G, M, N, true, STAGED>,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, G: num::Step, Tag, M: entries::Mode, const N: usize, const STAGED: bool>
    Occupied<'a, T, G, Tag, M, N, STAGED>
{
    pub(in crate::depot::arena::slab::external) fn new(
        entry: external::Entry<'a, T, G, M, N, true, STAGED>,
    ) -> Self {
        Self {
            entry,
            tag: marker::PhantomData,
        }
    }

    pub fn get_mut(&mut self) -> &mut T {
        &mut self.entry.value_mut().value
    }
}

impl<T, G: num::Step, Tag, const N: usize, const STAGED: bool>
    Occupied<'_, T, G, Tag, entries::Exclusive<true>, N, STAGED>
{
    pub fn get(&self) -> &T {
        &self.entry.value().value
    }
}

impl<T, G: num::Step, Tag, M: entries::Mode, const N: usize> Occupied<'_, T, G, Tag, M, N, true> {
    pub fn publish(self) {
        self.entry.commit();
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize>
    Occupied<'a, T, G, Tag, entries::Exclusive<true>, N, true>
{
    pub fn commit(self) -> Occupied<'a, T, G, Tag, entries::Exclusive<true>, N> {
        Occupied::new(self.entry.commit())
    }

    pub fn reject(self) -> T {
        self.commit().remove()
    }
}

impl<T, G: num::Step, Tag, M: entries::Mode, const N: usize> Occupied<'_, T, G, Tag, M, N> {
    pub fn key(&self) -> external::Key<G, Tag> {
        external::Key::new(self.entry.index().raw(), self.entry.value().generation)
    }

    pub fn remove(self) -> T {
        self.entry.remove().value
    }

    /// Destroys the value in place before unlinking or reusing its slot.
    pub fn discard(self) {
        self.entry.issue();
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize>
    Occupied<'a, T, G, Tag, entries::Exclusive<true>, N>
{
    pub fn is_full(&self) -> bool {
        let core = self.entry.core();
        core.live.get() == core.slots.count()
    }

    pub fn into_mut(self) -> &'a mut T {
        &mut self.entry.into_mut().value
    }

    pub fn retire(self) -> external::raw::Withdrawn<'a, T, G, N, true> {
        external::raw::Withdrawn::new(self)
    }
}

pub trait Owner<'a, T, G: num::Step, Tag, M: entries::Mode, const N: usize>: Sized {
    type Phase: depot::Predicate;
    type Miss;

    fn observe(
        proof: depot::raw::Proof<(Self, u32), Self::Phase>,
    ) -> Result<Position<'a, T, G, M, N>, Self::Miss>;
}

impl<'a, T, G: num::Step, Tag> Owner<'a, T, G, Tag, entries::Interior<true>, 1>
    for &'a shared::Storage<T, G, Tag>
{
    type Phase = Initialized<entries::Allocated>;
    type Miss = Miss<entries::Interior<true>>;

    fn observe(
        proof: Allocated<'a, T, G, Tag>,
    ) -> Result<Position<'a, T, G, entries::Interior<true>, 1>, Self::Miss> {
        let (owner, index) = proof.into_inner();
        // SAFETY: the proof retains this physical slot. Its current state is still dynamic.
        unsafe { slab::raw::Position::allocated(&owner.core, index) }
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize> Owner<'a, T, G, Tag, entries::Exclusive<true>, N>
    for &'a mut external::Exclusive<T, G, Tag, N>
{
    type Phase = capacity::Physical;
    type Miss = Self;

    fn observe(
        proof: depot::raw::Proof<(Self, u32), capacity::Physical>,
    ) -> Result<Position<'a, T, G, entries::Exclusive<true>, N>, Self> {
        let (owner, index) = proof.into_inner();
        let seen = unsafe { slab::raw::Position::allocated(&owner.core, index) };
        match seen.map(|live| live.index()) {
            Ok(index) => Ok(unsafe { slab::raw::Position::new(&owner.core, index) }),
            Err(_) => Err(owner),
        }
    }
}

impl<'a, T, G: num::Step, Tag, M: entries::Mode, const N: usize> Occupied<'a, T, G, Tag, M, N> {
    pub fn allocated<O: Owner<'a, T, G, Tag, M, N>>(
        proof: depot::raw::Proof<(O, u32), O::Phase>,
    ) -> Result<Self, O::Miss> {
        Ok(Self::new(O::observe(proof)?.take()))
    }
}

impl<'a, T, G: num::Step, Tag> Occupied<'a, T, G, Tag, entries::Interior<true>> {
    pub fn forget(self) {
        // SAFETY: the exclusive entry is consumed and its payload destructor is relinquished.
        unsafe { self.entry.release() };
    }

    pub fn try_bound(
        proof: Allocated<'a, T, G, Tag>,
        epoch: G,
    ) -> Result<Self, errors::Lookup<G, Tag, ()>> {
        let key = external::Key::new(*proof.key(), epoch);
        Ok(Self::new(
            slab::raw::Position::stamped(key, Owner::<T, G, Tag, _, 1>::observe(proof))?.take(),
        ))
    }
}
