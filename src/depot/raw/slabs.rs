use std::pin::Pin;

use cycle::Policy;

use crate::{
    base::num,
    depot::{
        arena::slab::{
            self, entries,
            external::{self, shared},
            key::cycle,
        },
        index::Initialized,
        queue::links,
    },
};

// SAFETY: the proof retains this exact pinned owner's initialized slot and shared loan.
unsafe impl<'a, T, G: num::Step, Tag> crate::depot::raw::Project<u32>
    for &'a external::Pinned<T, G, Tag>
{
    type Output = &'a T;

    unsafe fn project(self, index: u32) -> Self::Output {
        // SAFETY: the underlying pinned owner retains the same initialized physical index.
        &unsafe { (&self.inner).project(index) }.value
    }
}

// SAFETY: the original exclusive pinned loan survives in the projected occupied phase.
unsafe impl<'a, T, G: num::Step, Tag> crate::depot::raw::Project<u32>
    for Pin<&'a mut external::Pinned<T, G, Tag>>
{
    type Output = external::raw::Anchored<'a, T, G, Tag>;

    unsafe fn project(self, index: u32) -> Self::Output {
        let (_, inner) = self.split();
        // SAFETY: the underlying pinned owner retains this same live slot and exclusive loan.
        unsafe { external::raw::Anchored::pinned(inner.project(index).entry) }
    }
}

// SAFETY: the live proof retains this exact pinned owner's initialized slot and shared loan.
unsafe impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize, S>
    crate::depot::raw::Project<u32> for &'a slab::Pinned<T, Tag, MAX, RECYCLE, PARTITIONS, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    type Output = &'a T;

    unsafe fn project(self, index: u32) -> Self::Output {
        // SAFETY: a live slot is below the retained capacity, which excludes the sentinel.
        let index = unsafe { links::Index::new_raw(index) };
        // SAFETY: the original projection retains this initialized slot's shared loan.
        unsafe { self.core.read(index) }
    }
}

// SAFETY: the exact exclusive pinned loan remains in Anchored until its consuming transition.
unsafe impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize, S>
    crate::depot::raw::Project<u32>
    for Pin<&'a mut slab::Pinned<T, Tag, MAX, RECYCLE, PARTITIONS, S>>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    type Output = slab::raw::Anchored<'a, T, Tag, MAX, RECYCLE, PARTITIONS, S>;

    unsafe fn project(self, index: u32) -> Self::Output {
        // SAFETY: a live slot is below the retained capacity, which excludes the sentinel.
        let index = unsafe { links::Index::new_raw(index) };
        let store = self.into_ref().get_ref();
        // SAFETY: the original projection retains this exclusive pinned slot.
        let entry = unsafe { store.core.project(index) };
        // SAFETY: the live projection retains the original exclusive pinned store loan.
        unsafe { slab::raw::Anchored::pinned(entry) }
    }
}

// SAFETY: the allocated index retains this storage's exact physical extent.
unsafe impl<'a, T, G: num::Step, Tag> crate::depot::raw::Project<u32, entries::Allocated>
    for &'a shared::Storage<T, G, Tag>
{
    type Output = crate::depot::raw::Proof<
        (&'a shared::Storage<T, G, Tag>, u32),
        Initialized<entries::Allocated>,
    >;

    unsafe fn project(self, index: u32) -> Self::Output {
        unsafe { crate::depot::raw::Proof::new((self, index)) }
    }
}
