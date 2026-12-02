use std::{marker, mem, num};

use runtime::entry;

use crate::{
    base::num::bounded,
    depot::{
        arena::{
            hash::{self, runtime},
            slab::key,
        },
        map,
        queue::links,
    },
};

pub struct Vacant<'a, T, Tag, P = ()> {
    pub(in crate::depot::arena::hash) core: &'a mut hash::Core<T, Tag>,
    pub(in crate::depot::arena::hash) index: bounded::raw::U32<0, { u32::MAX - 1 }>,
    pub(in crate::depot::arena::hash) phase: marker::PhantomData<fn(P) -> P>,
}

impl<'a, T, Tag> Vacant<'a, T, Tag> {
    pub(in crate::depot) fn new(core: &'a mut hash::Core<T, Tag>) -> Option<Self> {
        let index = bounded::raw::U32::from_one(core.free?.position());
        Some(Self {
            core,
            index,
            phase: marker::PhantomData,
        })
    }

    pub fn insert(self, value: T) -> Vacant<'a, T, Tag, entry::Staged> {
        let core = self.core;
        let position = core.len;
        let next = unsafe { core.meta(self.index) }.next();
        unsafe {
            core.values
                .as_ptr()
                .add(self.index.into_usize())
                .write(mem::MaybeUninit::new(value));
            core.dense.as_ptr().add(position as usize).write(self.index);
            let meta = core.meta_mut(self.index);
            meta.slot = position;
        }
        core.free = next;
        core.len += 1;
        Vacant {
            core,
            index: self.index,
            phase: marker::PhantomData,
        }
    }
}
impl<'a, T, Tag> Vacant<'a, T, Tag, entry::Staged> {
    pub(super) fn index(
        entry: Self,
        bucket: map::raw::Vacant,
        hash: u64,
    ) -> entry::Live<'a, T, Tag, entry::Indexed> {
        let stored = unsafe { hash::Bucket::new(bucket.index()) };
        unsafe { entry.core.directory.insert(bucket, hash, entry.index) };
        unsafe {
            entry.core.meta_mut(entry.index).bucket = stored;
        }
        // SAFETY: the live slot now owns its published directory membership.
        unsafe { entry::Live::new(entry.core, entry.index) }
    }
}

impl<T, Tag> Vacant<'_, T, Tag, entry::Staged> {
    pub(super) fn vacate(owner: &mut Self) {
        let position = unsafe { owner.core.meta(owner.index) }.slot;
        // SAFETY: this exclusively borrowed live entry retains a nonzero core count.
        let len = unsafe { num::NonZero::<u32>::new_unchecked(owner.core.len) };
        let last = len.get() - 1;
        owner.core.len = last;
        if position != last {
            let moved = unsafe { *owner.core.dense.as_ptr().add(last as usize) };
            unsafe {
                owner
                    .core
                    .dense
                    .as_ptr()
                    .add(position as usize)
                    .write(moved);
                owner.core.meta_mut(moved).slot = position;
            }
        }
        let free = owner.core.free;
        let meta = unsafe { owner.core.meta_mut(owner.index) };
        if let Some(next) = meta.generation.checked_add(1) {
            meta.generation = next;
            meta.slot = hash::VACANT | free.map_or(hash::Meta::FREE, links::Index::raw);
            owner.core.free = Some(owner.index.into());
        } else {
            meta.slot = hash::VACANT | hash::Meta::FREE;
        }
    }
}

impl<'a, T, Tag> Vacant<'a, T, Tag, entry::Staged> {
    pub fn try_reserve<Q: Eq + ?Sized>(
        self,
        hash: u64,
        key: &Q,
    ) -> Result<map::Vacancy<Self, u64>, Collision<Self, Tag>>
    where
        T: AsRef<Q>,
    {
        // SAFETY: this staged value proves indexed < live <= capacity < buckets.
        unsafe { map::raw::spare(self, hash, |value| value.as_ref() == key) }
    }

    pub(in crate::depot::arena::hash) fn remove(mut self) -> T {
        Self::vacate(&mut self);
        unsafe { self.slot().assume_init_read() }
    }

    pub(in crate::depot::arena::hash) fn discard(mut self) {
        Self::vacate(&mut self);
        unsafe { self.slot().assume_init_drop() };
    }
}

impl<'a, T, Tag> map::Vacancy<Vacant<'a, T, Tag, entry::Staged>, u64> {
    pub fn get(&self) -> &T {
        self.source().get()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.source_mut().get_mut()
    }

    pub fn commit(self) -> entry::Live<'a, T, Tag, entry::Indexed> {
        let (staged, bucket, hash) = self.into_parts();
        Vacant::index(staged, bucket, hash)
    }
}

// SAFETY: the staged entry retains the exclusive core and its live directory.
unsafe impl<T, Tag> map::raw::Query for Vacant<'_, T, Tag, entry::Staged> {
    type Payload = bounded::raw::U32<0, { u32::MAX - 1 }>;
    type Value = T;
    type Occupied = Collision<Self, Tag>;

    fn table(&self) -> &map::raw::Table<Self::Payload> {
        &self.core.directory
    }

    fn value(entry: map::Found<&Self>) -> &T {
        let (owner, index) = entry.project();
        // SAFETY: a directory payload names a live value in this retained core.
        unsafe { owner.core.value(*index) }
    }

    fn occupied(entry: map::Found<Self>) -> Self::Occupied {
        let (owner, index) = entry.copied();
        // SAFETY: the collision retains its initialized slot and exact generation.
        let key = unsafe { owner.core.key_for(index) };
        (owner, key)
    }
}

impl<'a, T, Tag> Vacant<'a, T, Tag, entry::Staged> {
    pub fn slot_index(&self) -> links::Index {
        self.index.into()
    }
    pub fn key(&self) -> key::Handle<runtime::Domain<Tag>> {
        unsafe { self.core.key_for(self.index) }
    }
    pub fn get(&self) -> &T {
        unsafe { self.core.value(self.index) }
    }
    pub fn get_mut(&mut self) -> &mut T {
        unsafe { self.core.value_mut(self.index) }
    }
    pub fn into_mut(self) -> &'a mut T {
        unsafe { self.core.value_mut(self.index) }
    }
    fn slot(&mut self) -> &mut mem::MaybeUninit<T> {
        unsafe { &mut *self.core.values.as_ptr().add(self.index.into_usize()) }
    }
}

type Collision<S, Tag> = (S, key::Handle<runtime::Domain<Tag>>);
