use std::{
    convert::Infallible,
    marker,
    mem::{self, MaybeUninit},
    ptr,
};

use crate::{
    base::{
        cell::region::{Identity, Seed},
        num,
    },
    depot::{
        self,
        arena::slab::{
            self, Plane, entries, external,
            external::{errors, sealed::Slot},
            lookup,
        },
        capacity,
        queue::links,
    },
    mem::slot,
};

type Position<'a, T, G> = slab::raw::Position<'a, Stamped<T, G>, 1, entries::Interior<true>, 1>;
type Published<'a, T, G, Tag, const N: usize, R> =
    (Occupied<'a, T, G, Tag, entries::Exclusive<true>, N>, R);

pub struct Stamped<T, G: num::Step> {
    pub(in crate::depot) generation: G,
    pub(in crate::depot) value: T,
}

impl<T, G: num::Step> Stamped<T, G> {
    pub(in crate::depot::arena::slab::external) fn fields(
        slot: &mut MaybeUninit<Self>,
    ) -> (&mut MaybeUninit<T>, &mut MaybeUninit<G>) {
        let stamp = slot.as_mut_ptr();
        // SAFETY: both disjoint fields belong to this exclusive reservation.
        unsafe {
            (
                &mut *ptr::addr_of_mut!((*stamp).value).cast(),
                &mut *ptr::addr_of_mut!((*stamp).generation).cast(),
            )
        }
    }
}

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
        let stamp = Stamped {
            generation: self.generation,
            value,
        };
        Occupied(self.entry.install::<true>(stamp).occupied(self.tag))
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize> Vacant<'a, T, G, Tag, entries::Exclusive<true>, N> {
    pub fn try_place<R, E>(
        mut self,
        init: impl for<'p> FnOnce(
            slot::Vacant<'p, T, Identity<'p>>,
            Seed<'p, ((), ())>,
        ) -> Result<(super::Placed<'p, T, Identity<'p>>, R), E>,
    ) -> Result<Published<'a, T, G, Tag, N, R>, E> {
        let (value, epoch) = Stamped::fields(self.entry.uninit());
        let result = Seed::scope(value, |seed, value| {
            let (brand, seed) = seed.split();
            let (filled, result) = init(slot::Vacant::new(value).brand(&brand.token()), seed)?;
            mem::forget(filled);
            Ok::<_, E>(result)
        })?;
        epoch.write(self.generation);
        let live = slab::Written(self.entry).publish::<false>();
        Ok((Occupied(live.occupied(self.tag)), result))
    }

    pub fn index(&self) -> links::Index {
        self.entry.index()
    }
}

impl<'a, T, G: num::Step, Tag> Vacant<'a, T, G, Tag, entries::Interior<true>> {
    pub fn allocated(proof: Slot<'a, T, G, Tag>) -> Result<Self, slab::Vacancy> {
        let (owner, index) = proof.into_inner();
        let epoch = owner.next.get().ok_or(slab::Vacancy::NoIdentity)?;
        // SAFETY: the input retains this exact allocated slot. Occupancy is checked by allocated.
        let entry = unsafe {
            let slot = owner.core.header(index);
            owner.core.allocated(index, slot)
        }
        .ok_or(slab::Vacancy::Full)?;
        owner.next.set(epoch.next());
        Ok(Self::new(entry, epoch))
    }

    pub fn insert(self, value: T) -> external::Key<G, Tag> {
        let key = self.key();
        self.stage(value).publish();
        key
    }
}

type Held<'a, T, G, Tag, M, const N: usize, const STAGED: bool> =
    slab::raw::Occupied<'a, Stamped<T, G>, Tag, 1, M, N, true, STAGED>;

/// An initialized slot. Dropping an unpublished stage destroys its value and returns its slot.
pub struct Occupied<
    'a,
    T,
    G: num::Step,
    Tag = (),
    M: entries::Mode = entries::Exclusive<true>,
    const N: usize = 1,
    const STAGED: bool = false,
>(pub(in crate::depot::arena::slab::external) Held<'a, T, G, Tag, M, N, STAGED>);

impl<T, G: num::Step, Tag> From<&Occupied<'_, T, G, Tag>> for links::Index {
    fn from(held: &Occupied<'_, T, G, Tag>) -> Self {
        held.0.entry.index()
    }
}

impl<'a, T, G: num::Step, Tag, M: entries::Mode, const N: usize, const STAGED: bool>
    Occupied<'a, T, G, Tag, M, N, STAGED>
{
    pub fn get_mut(&mut self) -> &mut T {
        &mut self.0.get_mut().value
    }
}

impl<T, G: num::Step, Tag, const N: usize, const STAGED: bool>
    Occupied<'_, T, G, Tag, entries::Exclusive<true>, N, STAGED>
{
    pub fn get(&self) -> &T {
        &self.0.get().value
    }
}

impl<T, G: num::Step, Tag, M: entries::Mode, const N: usize> Occupied<'_, T, G, Tag, M, N, true> {
    pub fn publish(self) {
        self.0.entry.commit();
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize>
    Occupied<'a, T, G, Tag, entries::Exclusive<true>, N, true>
{
    pub fn commit(self) -> Occupied<'a, T, G, Tag, entries::Exclusive<true>, N> {
        Occupied(self.0.commit())
    }
}

impl<T, G: num::Step, Tag, M: entries::Mode, const N: usize> Occupied<'_, T, G, Tag, M, N> {
    pub fn key(&self) -> external::Key<G, Tag> {
        external::Key::new(self.0.entry.index().raw(), self.0.get().generation)
    }

    pub fn remove(self) -> T {
        self.0.remove().value
    }

    /// Destroys the value in place before unlinking or reusing its slot.
    pub fn discard(self) {
        self.0.entry.issue();
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize>
    Occupied<'a, T, G, Tag, entries::Exclusive<true>, N>
{
    pub fn is_full(&self) -> bool {
        let core = self.0.entry.core();
        core.live.get() == core.slots.count()
    }

    pub fn into_mut(self) -> &'a mut T {
        &mut self.0.into_mut().value
    }

    pub fn retire(self) -> external::Withdrawn<'a, T, G, N> {
        external::Withdrawn::new(self)
    }

    pub fn recover(
        proof: depot::raw::Proof<
            (&'a mut external::Exclusive<T, G, Tag, N>, u32),
            capacity::Physical,
        >,
    ) -> Result<Self, &'a mut external::Exclusive<T, G, Tag, N>> {
        let (owner, index) = proof.into_inner();
        let slot = unsafe { owner.core.header(index) };
        if slot.metadata.state.get() != slab::State::Occupied {
            return Err(owner);
        }
        Ok(external::Anchored::occupied(&owner.core, unsafe {
            links::Index::new_raw(index)
        }))
    }
}

impl<'a, T, G: num::Step, Tag> Occupied<'a, T, G, Tag, entries::Interior<true>> {
    fn observe(
        proof: Slot<'a, T, G, Tag>,
    ) -> Result<Position<'a, T, G>, lookup::Error<(), Infallible>> {
        let (owner, index) = proof.into_inner();
        // SAFETY: the proof retains this physical slot. Its current state is still dynamic.
        let slot = unsafe { owner.core.header(index) };
        slot.metadata.state.get().admit(index)?;
        Ok(unsafe { slab::raw::Position::new(&owner.core, links::Index::new_raw(index)) })
    }

    pub fn allocated(proof: Slot<'a, T, G, Tag>) -> Result<Self, lookup::Error<(), Infallible>> {
        Ok(Self(slab::raw::Occupied::new(Self::observe(proof)?)))
    }

    pub fn forget(self) {
        // SAFETY: the exclusive entry is consumed and its payload destructor is relinquished.
        unsafe { self.0.entry.release() };
    }

    pub fn try_bound(
        proof: Slot<'a, T, G, Tag>,
        epoch: G,
    ) -> Result<Self, errors::Lookup<G, Tag, ()>> {
        let key = external::Key::new(*proof.key(), epoch);
        let live = slab::raw::Position::stamped(key, Self::observe(proof))?;
        Ok(Self(slab::raw::Occupied::new(live)))
    }
}
