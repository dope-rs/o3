use std::{marker, mem, ops, pin::Pin, ptr};

pub use grant::Grant;
pub use occupied::Occupied;
pub use staged::Staged;
pub use vacant::Vacant;

use crate::{
    base::num,
    depot::{
        arena::slab::{self, Plane, entries, external},
        capacity,
        index::Initialized,
        queue::links,
    },
};

pub mod errors;
mod grant;
mod occupied;
pub mod raw;
pub mod shared;
mod staged;
mod vacant;

/// A typed external identity independent of the slab's private generation.
#[repr(C)]
#[derive(Debug)]
pub struct Key<G: num::Step, Tag = ()> {
    generation: G,
    index: u32,
    tag: marker::PhantomData<*mut Tag>,
}

pub struct Stamped<T, G: num::Step> {
    pub(in crate::depot) generation: G,
    pub(in crate::depot) value: T,
}

impl<T, G: num::Step> Stamped<T, G> {
    pub(in crate::depot) fn pinned(self: Pin<&mut Self>) -> Pin<&mut T> {
        // SAFETY: the pinned stamp never moves or replaces its payload before in-place Drop.
        unsafe { self.map_unchecked_mut(|stamp| &mut stamp.value) }
    }
}

/// Exclusive storage with non-wrapping logical identities.
pub struct Exclusive<T, G: num::Step, Tag = (), const PARTITIONS: usize = 1> {
    inner: slab::Store<Stamped<T, G>, Tag, 1, true, PARTITIONS>,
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

    fn check<B>(self, actual: G) -> Result<(), errors::Lookup<G, Tag, B>> {
        if self.generation == actual {
            Ok(())
        } else {
            Err(errors::Lookup::Generation { key: self, actual })
        }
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
        let inner = slab::Store {
            core: entries::Core::try_new(cap)?,
            tag: marker::PhantomData,
        };
        Ok(Self {
            inner,
            next: Some(G::INITIAL),
        })
    }
}

impl<T, Tag, const PARTITIONS: usize> Exclusive<T, num::Epoch, Tag, PARTITIONS> {
    pub const fn next(&self) -> Option<num::Epoch> {
        self.next
    }

    /// Raises the issuance floor; either exhausted domain remains exhausted.
    pub fn advance_to(&mut self, floor: Option<num::Epoch>) {
        self.next = self
            .next
            .zip(floor)
            .map(|(current, floor)| current.max(floor));
    }
}

impl<'a, T, G: num::Step, Tag, const PARTITIONS: usize> Exclusive<T, G, Tag, PARTITIONS> {
    pub fn capacity(&self) -> capacity::Count {
        self.inner.core.slots.count()
    }

    pub fn len(&self) -> capacity::Count {
        self.inner.len()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        let core = &mut self.inner.core;
        let slots = core.slots.as_ref();
        // SAFETY: this exclusive owner retains one distinct slot per live dense position.
        let dense = unsafe { core.slots.tail().get_unchecked(..core.len().get()) };
        dense.iter().map(move |index| {
            // SAFETY: each initialized index is visited once under the original exclusive loan.
            let slot = unsafe { slots.get_unchecked(index.get().assume_init() as usize) };
            unsafe { &mut (*slot.value_ptr()).value }
        })
    }

    pub fn get(&'a self, key: Key<G, Tag>) -> Option<&'a T> {
        let stamp = self.inner.value_at(key.index())?;
        (stamp.generation == key.generation()).then_some(&stamp.value)
    }

    pub fn current(
        physical: crate::depot::raw::Proof<(&'a Self, u32), capacity::Physical>,
    ) -> Option<Key<G, Tag>> {
        let (owner, index) = physical.into_inner();
        // SAFETY: the original physical proof covers this eager owner's initialized headers.
        let stamp = unsafe { entries::Occupied::allocated(&owner.inner.core, index) }
            .ok()?
            .read();
        Some(Key::new(index, stamp.generation))
    }

    /// Projects an admitted payload while retaining its exact owner, index, and predicate.
    pub fn value<P>(
        live: crate::depot::raw::Proof<(&'a Self, links::Index), Initialized<P>>,
    ) -> &'a T {
        let (owner, index) = live.into_inner();
        // SAFETY: the original initialized proof retains this stamped payload's loan.
        &unsafe { owner.inner.core.read(index) }.value
    }

    pub fn key_at(&'a self, index: u32) -> Option<Key<G, Tag>> {
        if index >= self.capacity().raw() {
            return None;
        }
        // SAFETY: this index is in the immutable extent of the borrowed owner.
        Self::current(unsafe { crate::depot::raw::Proof::new((self, index)) })
    }
}

impl<'a, T, G: num::Step, Tag, const PARTITIONS: usize> Exclusive<T, G, Tag, PARTITIONS> {
    /// Validates an identity once and retains exclusive access to its live slot.
    pub fn try_occupied(
        &'a mut self,
        key: Key<G, Tag>,
    ) -> Result<Occupied<'a, T, G, Tag, entries::Exclusive<true>, PARTITIONS>, errors::Lookup<G, Tag>>
    {
        let entry = entries::Occupied::try_at(&self.inner.core, key.index())
            .map_err(|cause| errors::Lookup::Physical { key, cause })?
            .take();
        key.check(entry.value().generation)?;
        Ok(Occupied::new(entry))
    }

    pub fn occupied(
        &'a mut self,
        key: Key<G, Tag>,
    ) -> Option<Occupied<'a, T, G, Tag, entries::Exclusive<true>, PARTITIONS>> {
        let entry = entries::Occupied::at(&self.inner.core, key.index())?.take();
        (entry.value().generation == key.generation()).then_some(Occupied::new(entry))
    }

    /// Borrows the current occupied owner at one physical position.
    pub fn occupied_at(
        &'a mut self,
        index: u32,
    ) -> Option<Occupied<'a, T, G, Tag, entries::Exclusive<true>, PARTITIONS>> {
        Some(Occupied::new(
            entries::Occupied::at(&self.inner.core, index)?.take(),
        ))
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize> Exclusive<T, G, Tag, N> {
    pub fn try_grant(&'a mut self) -> Result<Grant<'a, T, G, Tag, N>, slab::Vacancy> {
        let epoch = self.next.ok_or(slab::Vacancy::IdentityExhausted)?;
        let entry = self.inner.core.free().ok_or(slab::Vacancy::Full)?;
        Ok(Grant {
            entry,
            next: &mut self.next,
            generation: epoch,
            tag: marker::PhantomData,
        })
    }

    pub fn try_grant_in(
        &'a mut self,
        range: ops::Range<u32>,
    ) -> Result<Grant<'a, T, G, Tag, N>, slab::Vacancy> {
        let epoch = self.next.ok_or(slab::Vacancy::IdentityExhausted)?;
        let entry = self.inner.core.in_range(range).ok_or(slab::Vacancy::Full)?;
        Ok(Grant {
            entry,
            next: &mut self.next,
            generation: epoch,
            tag: marker::PhantomData,
        })
    }

    /// Physical absence precedes logical exhaustion; failure spends neither identity nor slot.
    pub fn try_except(
        &'a mut self,
        range: ops::Range<u32>,
        excluded: u32,
    ) -> Result<Grant<'a, T, G, Tag, N>, slab::Vacancy> {
        let free = entries::Free::in_range(&mut self.inner.core, range, excluded)
            .ok_or(slab::Vacancy::Full)?;
        let epoch = self.next.ok_or(slab::Vacancy::IdentityExhausted)?;
        Ok(Grant {
            entry: free.take(),
            next: &mut self.next,
            generation: epoch,
            tag: marker::PhantomData,
        })
    }
}

pub struct Pinned<T, G: num::Step, Tag = ()> {
    pub(in crate::depot) inner: slab::Pinned<external::Stamped<T, G>, Tag, 1, true, 1, slab::Lazy>,
    pub(in crate::depot) next: Option<G>,
}

impl<T, G: num::Step, Tag> Pinned<T, G, Tag> {
    pub(in crate::depot) fn split(
        self: Pin<&mut Self>,
    ) -> (
        &mut Option<G>,
        Pin<&mut slab::Pinned<external::Stamped<T, G>, Tag, 1, true, 1, slab::Lazy>>,
    ) {
        // SAFETY: inner remains pinned; next is a disjoint, unpinned identity field.
        let owner = unsafe { self.get_unchecked_mut() };
        (&mut owner.next, unsafe {
            Pin::new_unchecked(&mut owner.inner)
        })
    }

    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            inner: slab::Pinned::try_new(cap)?,
            next: Some(G::INITIAL),
        })
    }

    pub fn capacity(&self) -> capacity::Count {
        slab::Plane::count(&self.inner.core.slots)
    }

    pub fn try_grant(
        self: Pin<&mut Self>,
    ) -> Result<external::raw::Anchor<'_, T, G, Tag>, slab::Vacancy> {
        let (next, inner) = self.split();
        let epoch = next.ok_or(slab::Vacancy::IdentityExhausted)?;
        let entry = inner.vacant().ok_or(slab::Vacancy::Full)?.entry;
        Ok(external::raw::Anchor {
            entry,
            next,
            generation: epoch,
            tag: marker::PhantomData,
        })
    }

    pub fn try_occupied(
        self: Pin<&mut Self>,
        key: external::Key<G, Tag>,
    ) -> Result<external::raw::Anchored<'_, T, G, Tag>, errors::Lookup<G, Tag>> {
        let owner = self.into_ref().get_ref();
        let entry = entries::Occupied::try_at(&owner.inner.core, key.index())
            .map_err(|cause| errors::Lookup::Physical { key, cause })?
            .take();
        key.check(entry.value().generation)?;
        // SAFETY: this validated stamped value retains the original exclusive pinned loan.
        Ok(unsafe { external::raw::Anchored::pinned(entry) })
    }
}
/// A detached initialized value retaining its physical reservation.
pub struct Withdrawn<'a, T, G: num::Step, Tag = (), const N: usize = 1> {
    pub(in crate::depot::arena::slab::external) entry: entries::Entry<
        'a,
        external::Stamped<T, G>,
        1,
        entries::Exclusive<true>,
        N,
        slab::Heap,
        false,
        true,
    >,
    pub(in crate::depot::arena::slab::external) tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, G: num::Step, Tag, const N: usize> Withdrawn<'a, T, G, Tag, N> {
    pub fn get_mut(&mut self) -> &mut T {
        // SAFETY: this detached reservation owns the initialized stamped payload exclusively.
        unsafe { &mut (*self.entry.slot.value_ptr()).value }
    }

    /// Transfers destruction responsibility while retaining the slot until cleanup completes.
    pub fn into_uninit(self) -> Backing<'a, T, G, Tag, N> {
        let owner = mem::ManuallyDrop::new(self);
        Backing {
            entry: entries::Entry {
                core: owner.entry.core,
                slot: owner.entry.slot,
            },
            tag: marker::PhantomData,
        }
    }
}

impl<T, G: num::Step, Tag, const N: usize> Drop for Withdrawn<'_, T, G, Tag, N> {
    fn drop(&mut self) {
        // SAFETY: this detached owner alone retains the value's destruction.
        unsafe { self.entry.slot.drop_value() };
    }
}

/// The value's destructor belongs to its consumer; the reservation still prevents reuse.
pub struct Backing<'a, T, G: num::Step, Tag = (), const N: usize = 1> {
    entry: entries::Entry<
        'a,
        external::Stamped<T, G>,
        1,
        entries::Exclusive<true>,
        N,
        slab::Heap,
        false,
        true,
    >,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<T, G: num::Step, Tag, const N: usize> Backing<'_, T, G, Tag, N> {
    pub fn get_mut(&mut self) -> &mut mem::MaybeUninit<T> {
        // SAFETY: destruction has transferred; this exact payload storage stays exclusive.
        unsafe {
            &mut *ptr::addr_of_mut!((*self.entry.slot.value_ptr()).value)
                .cast::<mem::MaybeUninit<T>>()
        }
    }
}
