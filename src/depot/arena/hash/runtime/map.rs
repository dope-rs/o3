use std::marker;

use crate::{
    base::num::bounded,
    depot::{
        arena::{
            hash::{
                self, errors,
                runtime::{self, entry},
            },
            slab::key,
        },
        index::Initialized,
        map,
        queue::links,
    },
};

#[repr(transparent)]
pub struct Map<T, Tag = (), P = entry::Occupied> {
    pub(in crate::depot::arena::hash) core: hash::Core<T, Tag>,
    phase: marker::PhantomData<fn(P) -> P>,
}

impl<T, Tag, P> Map<T, Tag, P> {
    pub fn try_new(plan: hash::Plan) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: hash::Core::try_new(plan)?,
            phase: marker::PhantomData,
        })
    }
    pub const fn capacity(&self) -> usize {
        self.core.capacity()
    }
    pub const fn is_empty(&self) -> bool {
        self.core.len == 0
    }
    pub fn get(&self, key: key::Handle<runtime::Domain<Tag>>) -> Option<&T> {
        let index = self.core.lookup(key).ok()?;
        // SAFETY: lookup admitted this initialized slot under the retained loan.
        Some(unsafe { self.core.value(index) })
    }
    pub fn key_value_at(&self, index: usize) -> Option<(key::Handle<runtime::Domain<Tag>>, &T)> {
        let index = self.core.live_at(index)?;
        // SAFETY: the shared loan retains this initialized slot and its generation.
        Some(unsafe { (self.core.key_for(index), self.core.value(index)) })
    }
    pub fn values(&self) -> impl Iterator<Item = &T> {
        let dense = self.core.dense.as_ptr();
        let values = self.core.values.as_ptr();
        // SAFETY: the retained dense prefix names each initialized value exactly once.
        (0..self.core.len as usize).map(move |position| unsafe {
            let index = *dense.add(position);
            (&*values.add(index.into_usize())).assume_init_ref()
        })
    }
    pub fn entry(
        &mut self,
        key: key::Handle<runtime::Domain<Tag>>,
    ) -> Result<entry::Live<'_, T, Tag, P>, errors::Lookup<Tag>> {
        let index = self.core.lookup(key)?;
        // SAFETY: only Occupied and () Maps admit values, preserving their exact membership authority.
        Ok(unsafe { entry::Live::new(&mut self.core, index) })
    }
    pub fn entry_at(&mut self, index: usize) -> Option<entry::Live<'_, T, Tag, P>> {
        let index = self.core.live_at(index)?;
        // SAFETY: this unchanged owner retains the admitted live slot and its Map authority.
        Some(unsafe { entry::Live::new(&mut self.core, index) })
    }
}

impl<T, Tag> Map<T, Tag> {
    pub const fn len(&self) -> usize {
        self.core.len as usize
    }
    pub fn key_at(&self, index: usize) -> Option<key::Handle<runtime::Domain<Tag>>> {
        let index = self.core.live_at(index)?;
        // SAFETY: the shared loan retains the admitted slot and its generation.
        Some(unsafe { self.core.key_for(index) })
    }
    pub fn try_entry<E>(
        &mut self,
        hash: u64,
        eq: impl Fn(&T) -> Result<bool, E>,
    ) -> Entry<'_, T, Tag, E> {
        Ok(
            match map::raw::Insertion::try_entry(&mut self.core, hash, eq)? {
                map::Entry::Occupied(entry) => map::Entry::Occupied(entry.with_phase()),
                map::Entry::Vacant(entry) => map::Entry::Vacant(entry),
            },
        )
    }
    pub fn try_vacant(
        &mut self,
        hash: u64,
        eq: impl Fn(&T) -> bool,
    ) -> Result<entry::Vacancy<'_, T, Tag>, errors::Create<Tag>> {
        let capacity = self.capacity();
        match map::raw::Insertion::entry(&mut self.core, hash, eq) {
            map::Entry::Occupied(entry) => Err(errors::Create::Occupied { key: entry.key() }),
            map::Entry::Vacant(None) => Err(errors::Create::Full { capacity }),
            map::Entry::Vacant(Some(entry)) => Ok(entry),
        }
    }
    pub fn get_mut(&mut self, key: key::Handle<runtime::Domain<Tag>>) -> Option<&mut T> {
        Some(self.entry(key).ok()?.into_mut())
    }
    pub fn bind<'a, C>(live: IndexedLoan<'a, T, Tag, C>) -> (entry::Live<'a, T, Tag>, C) {
        let ((map, context), index) = live.into_inner();
        let index = bounded::raw::U32::from_one(index.position());
        // SAFETY: the original Map loan proves this initialized indexed slot.
        (unsafe { entry::Live::new(&mut map.core, index) }, context)
    }
}

impl<T, Tag> Map<T, Tag, ()> {
    pub fn vacant(&mut self) -> Option<hash::Vacant<'_, T, Tag>> {
        hash::Vacant::new(&mut self.core)
    }
    pub fn find(
        &mut self,
        hash: u64,
        eq: impl Fn(&T) -> bool,
    ) -> Option<entry::Live<'_, T, Tag, entry::Indexed>> {
        map::raw::Query::find(&mut self.core, hash, eq)
    }
}

// SAFETY: the shared Map loan preserves its directory and initialized resident slots.
unsafe impl<T, Tag, P> map::raw::Query for &Map<T, Tag, P> {
    const SPARE: bool = true;
    type Payload = bounded::raw::U32<0, { u32::MAX - 1 }>;
    type Value = T;
    type Occupied = key::Handle<runtime::Domain<Tag>>;
    fn table(&self) -> &map::raw::Table<Self::Payload> {
        &self.core.directory
    }
    fn value(entry: map::Found<&Self>) -> &T {
        let (owner, payload) = entry.project();
        // SAFETY: the directory contains only live positions in this retained owner.
        unsafe { owner.core.value(*payload) }
    }
    fn occupied(entry: map::Found<Self>) -> Self::Occupied {
        let (owner, index) = entry.copied();
        // SAFETY: the directory proves the exact initialized slot and generation.
        unsafe { owner.core.key_for(index) }
    }
}

type Entry<'a, T, Tag, E> =
    Result<map::Entry<entry::Live<'a, T, Tag>, Option<entry::Vacancy<'a, T, Tag>>>, E>;
type IndexedLoan<'a, T, Tag, C> = crate::depot::raw::Proof<
    ((&'a mut Map<T, Tag>, C), links::Index),
    Initialized<runtime::Indexed>,
>;
