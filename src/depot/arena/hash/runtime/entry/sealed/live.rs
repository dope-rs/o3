use std::marker;

use crate::base::num::bounded;
use crate::depot::{
    arena::{
        hash::{self, runtime},
        slab::key,
    },
    map,
    queue::links,
};

type Key<Tag> = key::Handle<runtime::Domain<Tag>>;

/// An initialized resident entry carrying its directory membership phase.
pub struct Live<'a, T, Tag = (), P = Occupied> {
    pub(in crate::depot::arena::hash) core: &'a mut hash::raw::Core<T, Tag>,
    pub(in crate::depot::arena::hash) index: bounded::raw::U32<0, { u32::MAX - 1 }>,
    pub(in crate::depot::arena::hash) phase: marker::PhantomData<fn(P) -> P>,
}

pub enum Phase<'a, T, Tag = ()> {
    Indexed(Live<'a, T, Tag, Indexed>),
    Staged(Live<'a, T, Tag, Staged>),
}

impl<'a, T, Tag> Live<'a, T, Tag, ()> {
    pub fn into_phase(self) -> Phase<'a, T, Tag> {
        hash::raw::phase(self)
    }

    pub fn unindex(self) -> Live<'a, T, Tag, Staged> {
        match self.into_phase() {
            Phase::Indexed(entry) => entry.unindex(),
            Phase::Staged(entry) => entry,
        }
    }

    pub fn discard(self) {
        hash::raw::discard(self.unindex());
    }
}

/// An indexed slot with removal-only directory authority.
pub struct Occupied;
/// An indexed slot whose owner permits a retained unindexed value.
pub struct Indexed;
/// An initialized slot absent from its resident directory.
pub struct Staged;

impl<'a, T, Tag> Live<'a, T, Tag, Occupied> {
    /// Points to this live row without borrowing any field of the value.
    pub fn as_ptr(&self) -> *mut T {
        // SAFETY: this occupied entry supplies its own initialized slot index.
        unsafe { hash::raw::Core::project(self, self.slot_index()) }
    }

    pub fn remove(self) -> T {
        // SAFETY: retiring this indexed row transfers its initialized value to the caller.
        unsafe { hash::raw::release(hash::raw::retire::<_, _, false>(self)).assume_init_read() }
    }

    pub fn discard(self) {
        hash::raw::discard(hash::raw::retire::<_, _, false>(self));
    }
}

impl<'a, T, Tag> Live<'a, T, Tag, Indexed> {
    pub fn unindex(self) -> Live<'a, T, Tag, Staged> {
        hash::raw::retire::<_, _, true>(self.occupied())
    }

    pub(in crate::depot::arena::hash) fn occupied(self) -> Live<'a, T, Tag, Occupied> {
        Live {
            core: self.core,
            index: self.index,
            phase: marker::PhantomData,
        }
    }
}

const _: () = {
    assert!(size_of::<Live<'static, u64, (), ()>>() == 2 * size_of::<usize>());
    assert!(size_of::<Live<'static, u64, (), Occupied>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<Option<Live<'static, u64, (), Occupied>>>()
            == size_of::<Live<'static, u64, (), Occupied>>()
    );
    assert!(size_of::<Live<'static, u64, (), Staged>>() == 2 * size_of::<usize>());
};

impl<'a, T, Tag> Live<'a, T, Tag, Staged> {
    pub fn try_reserve<Q: Eq + ?Sized>(
        self,
        hash: u64,
        key: &Q,
    ) -> Result<map::Vacancy<Self, u64>, (Self, Key<Tag>)>
    where
        T: AsRef<Q>,
    {
        // SAFETY: this unindexed live row guarantees a spare bucket in its directory.
        match unsafe { map::raw::spare(self, hash, |value| value.as_ref() == key) } {
            map::Entry::Vacant(vacant) => Ok(vacant.with_phase(hash)),
            map::Entry::Occupied(occupied) => Err(occupied),
        }
    }
}

impl<'a, T, Tag> map::Vacancy<Live<'a, T, Tag, Staged>, u64> {
    pub fn get(&self) -> &T {
        self.source().get()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.source_mut().get_mut()
    }

    pub fn commit(self) -> Live<'a, T, Tag, Indexed> {
        let (entry, bucket, hash) = self.into_parts();
        // SAFETY: this reservation retains the exact entry, hash and vacant bucket together.
        unsafe { hash::raw::publish(entry, bucket, hash) }
    }
}

impl<'a, T, Tag, P> Live<'a, T, Tag, P> {
    pub fn slot_index(&self) -> links::Index {
        self.index.into()
    }

    pub fn key(&self) -> Key<Tag> {
        // SAFETY: the entry retains its original initialized slot.
        unsafe { self.core.key_for(self.index) }
    }

    pub fn get(&self) -> &T {
        // SAFETY: the initialized value stays live for this shared reborrow.
        unsafe { self.core.value(self.index) }
    }

    pub fn get_mut(&mut self) -> &mut T {
        // SAFETY: the exclusive reborrow retains the initialized slot.
        unsafe { self.core.value_mut(self.index) }
    }

    pub fn into_mut(self) -> &'a mut T {
        // SAFETY: consuming the entry transfers its exclusive loan to its initialized value.
        unsafe { self.core.value_mut(self.index) }
    }
}
