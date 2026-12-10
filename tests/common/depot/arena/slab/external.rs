use std::{cell::Cell, convert::Infallible, marker, ops, ptr};

use o3::{
    alloc,
    base::num,
    depot::{
        self,
        arena::slab::{
            self, entries,
            external::{self, errors, shared},
            key::{self, cycle},
            lookup,
        },
        capacity,
        index::Initialized,
    },
};

pub struct Pinned<'a> {
    pub address: Cell<*const Self>,
    drops: &'a Cell<u8>,
    _pin: marker::PhantomPinned,
}

impl<'a> Pinned<'a> {
    pub fn new(drops: &'a Cell<u8>) -> Self {
        Self {
            address: Cell::new(ptr::null()),
            drops,
            _pin: marker::PhantomPinned,
        }
    }
}

impl Drop for Pinned<'_> {
    fn drop(&mut self) {
        assert!(ptr::eq(self, self.address.get()));
        self.drops.set(self.drops.get() + 1);
    }
}

pub struct Slots<T, G: num::Step, Tag = ()> {
    storage: shared::Storage<T, G, Tag>,
    count: u32,
}

type Place<'a, T, G, Tag> =
    depot::raw::Proof<(&'a shared::Storage<T, G, Tag>, u32), Initialized<entries::Allocated>>;
type Entry<'a, T, G, Tag> = external::Occupied<'a, T, G, Tag, entries::Interior<true>>;

impl<T, G: num::Step, Tag> Slots<T, G, Tag> {
    pub fn try_new(count: capacity::Count) -> Result<Self, alloc::Error> {
        Ok(Self {
            storage: shared::Storage::try_new(count)?,
            count: count.raw(),
        })
    }

    fn place(&self, index: u32) -> Place<'_, T, G, Tag> {
        assert!(index < self.count);
        unsafe { depot::raw::Proof::new((&self.storage, index)) }
    }

    pub fn try_entry(
        &self,
        key: external::Key<G, Tag>,
    ) -> Result<Entry<'_, T, G, Tag>, errors::Lookup<G, Tag, ()>> {
        external::Occupied::try_bound(self.place(key.index()), key.generation())
    }

    pub fn try_entry_at(
        &self,
        index: u32,
    ) -> Result<Entry<'_, T, G, Tag>, lookup::Error<(), Infallible>> {
        external::Occupied::allocated(self.place(index))
    }

    pub fn vacancy_at(
        &self,
        index: u32,
    ) -> Result<external::Vacant<'_, T, G, Tag, entries::Interior<true>>, slab::Vacancy> {
        external::Vacant::allocated(self.place(index))
    }
}

impl<T, G: num::Step, Tag> ops::Deref for Slots<T, G, Tag> {
    type Target = shared::Storage<T, G, Tag>;

    fn deref(&self) -> &Self::Target {
        &self.storage
    }
}

pub trait Occupy<T>: Sized {
    type Key;
    type Live;

    fn occupy(self, value: T) -> (Self::Key, Self::Live);

    fn insert(self, value: T) -> Self::Key {
        self.occupy(value).0
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, S> Occupy<T>
    for slab::raw::Anchored<'a, T, Tag, MAX, RECYCLE, N, S, false>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
    S: slab::Storage,
{
    type Key = key::Handle<Tag, MAX>;
    type Live = slab::raw::Anchored<'a, T, Tag, MAX, RECYCLE, N, S>;

    fn occupy(mut self, value: T) -> (Self::Key, Self::Live) {
        self.uninit().write(value);
        unsafe { self.publish() }
    }
}

impl<'a, T, G: num::Step, Tag> Occupy<T> for external::raw::Anchor<'a, T, G, Tag> {
    type Key = external::Key<G, Tag>;
    type Live = external::raw::Anchored<'a, T, G, Tag>;

    fn occupy(mut self, value: T) -> (Self::Key, Self::Live) {
        self.uninit().write(value);
        unsafe { self.publish() }
    }
}
