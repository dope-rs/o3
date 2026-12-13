use std::{marker, ops, pin::Pin};

pub use grant::Grant;
pub use sealed::anchors::{Anchored, Withdrawn};
pub use sealed::entries::{Occupied, Stamped, Vacant};
pub use sealed::position::{Address, Paired, Position};

use crate::{
    base::num,
    depot::{
        self,
        arena::slab::{self, Plane, entries, external},
        capacity,
        index::Initialized,
        queue::links,
    },
};

pub mod errors;
mod grant;
mod sealed;
pub mod shared;

type Entry<'a, T, G, M, const N: usize, const LIVE: bool, const ISSUED: bool, S = slab::Heap> =
    slab::raw::Entry<'a, Stamped<T, G>, 1, M, N, S, LIVE, ISSUED>;

/// A typed external identity independent of the slab's private generation.
#[repr(C)]
#[derive(Debug)]
pub struct Key<G: num::Step, Tag = ()> {
    generation: G,
    index: u32,
    tag: marker::PhantomData<*mut Tag>,
}

/// Exclusive storage with non-wrapping logical identities.
pub struct Exclusive<T, G: num::Step, Tag = (), const PARTITIONS: usize = 1> {
    pub(in crate::depot) core:
        slab::raw::Core<Stamped<T, G>, 1, entries::Exclusive<true>, PARTITIONS>,
    tag: marker::PhantomData<fn() -> Tag>,
    next: Option<G>,
}

impl<G: num::Step, Tag> Key<G, Tag> {
    #[must_use]
    pub const fn new(index: u32, epoch: G) -> Self {
        Self {
            generation: epoch,
            index,
            tag: marker::PhantomData,
        }
    }

    #[must_use]
    pub const fn index(self) -> u32 {
        self.index
    }

    #[must_use]
    pub const fn generation(self) -> G {
        self.generation
    }
}

impl<G: num::Step, Tag> Clone for Key<G, Tag> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<G: num::Step, Tag> Copy for Key<G, Tag> {}

impl<G: num::Step, Tag> PartialEq for Key<G, Tag> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.generation == other.generation
    }
}

impl<G: num::Step, Tag> Eq for Key<G, Tag> {}

impl<T, G: num::Step, Tag, const PARTITIONS: usize> Exclusive<T, G, Tag, PARTITIONS> {
    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: slab::raw::Core::try_new(cap)?,
            tag: marker::PhantomData,
            next: Some(G::INITIAL),
        })
    }
}

impl<'a, T, G: num::Step, Tag, const PARTITIONS: usize> Exclusive<T, G, Tag, PARTITIONS> {
    pub fn capacity(&self) -> capacity::Count {
        self.core.slots.count()
    }

    pub fn len(&self) -> capacity::Count {
        self.core.live.get()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.core.values_mut().map(|stamp| &mut stamp.value)
    }

    pub fn get(&'a self, key: Key<G, Tag>) -> Option<&'a T> {
        let stamp = slab::raw::Position::try_at(&self.core, key.index())
            .ok()?
            .read();
        (stamp.generation == key.generation()).then_some(&stamp.value)
    }
}

impl<'a, T, G: num::Step, Tag, const PARTITIONS: usize> Exclusive<T, G, Tag, PARTITIONS> {
    /// Validates an identity once and retains exclusive access to its live slot.
    pub fn try_occupied(
        &'a mut self,
        key: Key<G, Tag>,
    ) -> Result<Occupied<'a, T, G, Tag, entries::Exclusive<true>, PARTITIONS>, errors::Lookup<G, Tag>>
    {
        let seen = slab::raw::Position::try_at(&self.core, key.index());
        let live = slab::raw::Position::stamped(key, seen)?;
        Ok(Occupied(slab::raw::Occupied::new(live)))
    }

    /// Borrows the current occupied owner at one physical position.
    pub fn occupied_at(
        &'a mut self,
        index: u32,
    ) -> Option<Occupied<'a, T, G, Tag, entries::Exclusive<true>, PARTITIONS>> {
        let live = slab::raw::Position::try_at(&self.core, index).ok()?;
        Some(Occupied(slab::raw::Occupied::new(live)))
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize> Exclusive<T, G, Tag, N> {
    pub fn try_grant(&'a mut self) -> Result<Grant<'a, T, G, Tag, N>, slab::Vacancy> {
        Grant::try_new(&self.core, &mut self.next)
    }

    pub fn try_grant_in(
        &'a mut self,
        range: ops::Range<u32>,
    ) -> Result<Grant<'a, T, G, Tag, N>, slab::Vacancy> {
        let epoch = self.next.ok_or(slab::Vacancy::NoIdentity)?;
        let entry = self.core.in_range(range).ok_or(slab::Vacancy::Full)?;
        Ok(Grant::new(entry, &mut self.next, epoch))
    }

    /// Physical absence precedes logical exhaustion; failure spends neither identity nor slot.
    pub fn try_except(
        &'a mut self,
        range: ops::Range<u32>,
        excluded: u32,
    ) -> Result<Grant<'a, T, G, Tag, N>, slab::Vacancy> {
        let free = slab::raw::Free::in_range(&mut self.core, range, excluded)
            .ok_or(slab::Vacancy::Full)?;
        let epoch = self.next.ok_or(slab::Vacancy::NoIdentity)?;
        Ok(Grant::new(free.take(), &mut self.next, epoch))
    }
}

type PinnedCore<T, G> = slab::raw::Core<Stamped<T, G>, 1, entries::Exclusive<true>, 1, slab::Lazy>;

pub struct Pinned<T, G: num::Step, Tag = ()> {
    pub(in crate::depot) core: PinnedCore<T, G>,
    next: Option<G>,
    tag: marker::PhantomData<fn() -> Tag>,
    _pin: marker::PhantomPinned,
}

impl<T, G: num::Step, Tag> Pinned<T, G, Tag> {
    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: slab::raw::Core::try_new(cap)?,
            tag: marker::PhantomData,
            _pin: marker::PhantomPinned,
            next: Some(G::INITIAL),
        })
    }

    pub fn try_grant(
        self: Pin<&mut Self>,
    ) -> Result<Grant<'_, T, G, Tag, 1, slab::Lazy>, slab::Vacancy> {
        let (core, next) = Anchored::parts(self);
        Grant::try_new(core, next)
    }

    pub fn try_occupied(
        self: Pin<&mut Self>,
        key: external::Key<G, Tag>,
    ) -> Result<Anchored<'_, T, G, Tag>, errors::Lookup<G, Tag>> {
        let core = &self.into_ref().get_ref().core;
        let entry =
            slab::raw::Position::stamped(key, slab::raw::Position::try_at(core, key.index()))?
                .take();
        Ok(Anchored {
            entry,
            tag: marker::PhantomData,
        })
    }
}

// SAFETY: the original exclusive pinned loan survives in the projected occupied phase.
unsafe impl<'a, T, G: num::Step, Tag> depot::raw::Project<u32> for Pin<&'a mut Pinned<T, G, Tag>> {
    type Output = Anchored<'a, T, G, Tag>;

    fn project(live: depot::raw::Proof<(Self, u32), Initialized<()>>) -> Anchored<'a, T, G, Tag> {
        let (owner, raw) = live.into_inner();
        Anchored::at(&owner.into_ref().get_ref().core, raw)
    }
}

// SAFETY: the initialized proof retains this exact shared stamped payload.
unsafe impl<'a, T, G: num::Step, Tag, const N: usize, P> depot::raw::Project<links::Index, P>
    for &'a Exclusive<T, G, Tag, N>
{
    type Output = &'a T;

    fn project(live: depot::raw::Proof<(Self, links::Index), Initialized<P>>) -> &'a T {
        let (owner, index) = live.into_inner();
        Anchored::read(&owner.core, index)
    }
}

// SAFETY: consuming the exclusive root loan transfers access to its single proven live slot.
unsafe impl<'a, T, G: num::Step, Tag, const N: usize, P> depot::raw::Project<links::Index, P>
    for &'a mut Exclusive<T, G, Tag, N>
{
    type Output = Occupied<'a, T, G, Tag, entries::Exclusive<true>, N>;

    fn project(
        live: depot::raw::Proof<(Self, links::Index), Initialized<P>>,
    ) -> Occupied<'a, T, G, Tag, entries::Exclusive<true>, N> {
        let (owner, index) = live.into_inner();
        Anchored::occupied(&owner.core, index)
    }
}

// SAFETY: the retained owner keeps the initialized neighbor live for this shared borrow.
unsafe impl<'a, T, G: num::Step, Tag, const N: usize, P> depot::raw::Project<links::Index, P>
    for &'a Occupied<'_, T, G, Tag, entries::Exclusive<true>, N>
{
    type Output = &'a T;

    fn project(live: depot::raw::Proof<(Self, links::Index), Initialized<P>>) -> &'a T {
        let (owner, index) = live.into_inner();
        Anchored::read(owner.0.entry.core(), index)
    }
}
