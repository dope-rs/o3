use runtime::entry;
use std::marker;
pub use vacancy::Vacancy;

use crate::{
    base::num::bounded,
    depot::{
        arena::{
            hash::{self, runtime},
            slab::key,
        },
        index::Initialized,
        map,
        queue::links,
    },
};

mod vacancy;

/// An initialized resident entry carrying its directory membership phase.
pub struct Live<'a, T, Tag = (), P = entry::Occupied> {
    pub(in crate::depot::arena::hash) core: &'a mut hash::Core<T, Tag>,
    pub(in crate::depot::arena::hash) index: bounded::raw::U32<0, { u32::MAX - 1 }>,
    phase: marker::PhantomData<fn(P) -> P>,
}

pub enum Phase<'a, T, Tag = ()> {
    Indexed(Live<'a, T, Tag, Indexed>),
    Staged(hash::Vacant<'a, T, Tag, Staged>),
}

impl<'a, T, Tag> Live<'a, T, Tag, ()> {
    pub fn into_phase(self) -> Phase<'a, T, Tag> {
        if unsafe { self.core.meta(self.index) }.bucket == hash::Bucket::NONE {
            Phase::Staged(hash::Vacant {
                core: self.core,
                index: self.index,
                phase: marker::PhantomData,
            })
        } else {
            Phase::Indexed(self.with_phase())
        }
    }

    pub fn unindex(self) -> hash::Vacant<'a, T, Tag, Staged> {
        match self.into_phase() {
            Phase::Indexed(entry) => entry.unindex(),
            Phase::Staged(entry) => entry,
        }
    }

    pub fn discard(self) {
        self.unindex().discard();
    }
}

/// An indexed slot with removal-only directory authority.
pub struct Occupied;
/// An indexed slot whose owner permits a retained unindexed value.
pub struct Indexed;
/// An initialized slot absent from its resident directory.
pub struct Staged;

impl<'a, T, Tag> entry::Live<'a, T, Tag, Occupied> {
    /// Projects storage without borrowing the whole value.
    /// Raw accesses must stay within this owner loan and preserve existing field loans.
    pub fn project_raw(
        live: crate::depot::raw::Proof<(&Self, links::Index), Initialized<runtime::Indexed>>,
    ) -> *mut T {
        let (owner, index) = live.into_inner();
        // SAFETY: the original indexed proof bounds this row in the retained value plane.
        unsafe { owner.core.values.as_ptr().add(index.get()).cast::<T>() }
    }

    pub fn remove(self) -> T {
        self.unindex().remove()
    }
    pub fn discard(self) {
        self.unindex().discard();
    }

    fn unindex(self) -> hash::Vacant<'a, T, Tag, Staged> {
        let bucket = hash::Bucket::occupied(&self);
        // SAFETY: this indexed loan retires its directory entry. The caller
        // vacates the slot or clears its reverse link before exposing it again.
        unsafe { map::raw::Hole::retire(&mut *self.core, bucket) };
        hash::Vacant {
            core: self.core,
            index: self.index,
            phase: marker::PhantomData,
        }
    }
}

impl<'a, T, Tag> entry::Live<'a, T, Tag, Indexed> {
    pub fn unindex(self) -> hash::Vacant<'a, T, Tag, Staged> {
        let entry = self.with_phase::<Occupied>().unindex();
        // SAFETY: this exclusive loan owns the indexed value. Its empty reverse
        // link persists through staging and later slot reuse in this Registry.
        unsafe { entry.core.meta_mut(entry.index).bucket = hash::Bucket::NONE };
        entry
    }
}

const _: () = {
    assert!(size_of::<Live<'static, u64, (), ()>>() == 2 * size_of::<usize>());
    assert!(size_of::<entry::Live<'static, u64, (), Occupied>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<Option<entry::Live<'static, u64, (), Occupied>>>()
            == size_of::<entry::Live<'static, u64, (), Occupied>>()
    );
    assert!(size_of::<hash::Vacant<'static, u64, (), Staged>>() == 2 * size_of::<usize>());
};

impl<'a, T, Tag, P> Live<'a, T, Tag, P> {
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
}

impl<'a, T, Tag, P> Live<'a, T, Tag, P> {
    /// # Safety
    /// `index` identifies a live entry in `core` with membership phase `P`.
    pub(in crate::depot::arena::hash) unsafe fn new(
        core: &'a mut hash::Core<T, Tag>,
        index: bounded::raw::U32<0, { u32::MAX - 1 }>,
    ) -> Self {
        Self {
            core,
            index,
            phase: marker::PhantomData,
        }
    }
}

impl<'a, T, Tag, P> Live<'a, T, Tag, P> {
    pub(in crate::depot::arena::hash) fn with_phase<N>(self) -> entry::Live<'a, T, Tag, N> {
        entry::Live {
            core: self.core,
            index: self.index,
            phase: marker::PhantomData,
        }
    }
    pub fn into_mut(self) -> &'a mut T {
        unsafe { self.core.value_mut(self.index) }
    }
}
