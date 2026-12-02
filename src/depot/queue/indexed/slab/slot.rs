use std::{mem, num::NonZero, ops};

use slab::phase;

use crate::depot::{array::Index, queue::links};

use crate::depot::{
    arena::slab::key,
    capacity,
    queue::{indexed::slab, tagged},
};

/// An admitted slot retaining its owner and exact membership phase.
#[must_use]
pub struct Slot<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    H: crate::depot::raw::IndexedHook = links::Hook,
    const N: usize = 0,
    C: crate::depot::raw::Count = capacity::Count,
    const LINKED: bool = true,
> {
    pub(in crate::depot) core: &'a mut slab::Slab<T, Tag, MAX, H, N, C>,
    pub(in crate::depot) index: links::Index,
}

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
    const LINKED: bool,
> Slot<'a, T, Tag, MAX, H, N, C, LINKED>
{
    pub(in crate::depot) fn value(&self) -> *mut mem::MaybeUninit<T> {
        // SAFETY: this admitted slot belongs to an allocated block.
        unsafe { self.core.block.value(self.index) }
    }
    pub(in crate::depot) fn into_owner(
        self,
    ) -> (&'a mut slab::Slab<T, Tag, MAX, H, N, C>, links::Index) {
        (self.core, self.index)
    }
}

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
> Slot<'a, T, Tag, MAX, H, N, C>
{
    pub fn key(&self) -> key::Handle<Tag, MAX, true> {
        // SAFETY: this occupied slot retains its initialized metadata and generation.
        unsafe { self.core.block.key(self.index) }
    }
    pub fn into_mut(self) -> &'a mut T {
        // SAFETY: this consuming transition retains the original exclusive source lifetime.
        unsafe { (&mut *self.value()).assume_init_mut() }
    }
}

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
> Slot<'a, T, Tag, MAX, H, N, C, false>
{
    pub(in crate::depot::queue) fn read(self) -> T {
        // SAFETY: this detached owner transfers its initialized value exactly once.
        let value = unsafe { (&*self.value()).assume_init_read() };
        self.forget();
        value
    }
    pub(in crate::depot::queue) fn into_spare(self) -> (T, slab::Vacant<'a, T, Tag, MAX, H, N, C>) {
        // SAFETY: the consumed detached phase owns one initialized value.
        let value = unsafe { (&*self.value()).assume_init_read() };
        unsafe { self.core.block.state_mut() }.len -= 1;
        let (core, index) = self.into_owner();
        (
            value,
            slab::Vacant {
                core,
                index,
                phase: phase::Vacant,
            },
        )
    }
    pub(in crate::depot::queue) fn discard(self) {
        unsafe { (&mut *self.value()).assume_init_drop() };
        self.forget();
    }
    pub(in crate::depot::queue) fn forget(self) {
        // SAFETY: the detached slot transfers its payload duty before metadata retirement.
        unsafe {
            self.core.block.state_mut().len -= 1;
            self.core.block.release::<true>(self.index);
        }
    }
}

impl<'a, T, Tag, const MAX: u32, C: crate::depot::raw::Count>
    Slot<'a, T, Tag, MAX, links::Hook, 0, C>
{
    pub(in crate::depot::queue) fn detach(self) -> Slot<'a, T, Tag, MAX, links::Hook, 0, C, false> {
        unsafe {
            let hook = crate::depot::raw::Hooks::hook_raw(&self.core.block, self.index);
            self.core
                .chain
                .detach_hook::<false, 0, _>(&self.core.block, self.index, hook)
                .0
                .idle();
        }
        Slot {
            core: self.core,
            index: self.index,
        }
    }
    pub fn push_back(self) {
        // SAFETY: this occupied slot retains its reciprocal membership.
        let hook = unsafe { crate::depot::raw::Hooks::hook_raw(&self.core.block, self.index) };
        unsafe {
            self.core
                .chain
                .rotate(&self.core.block, self.index, hook, false)
        };
    }
    pub fn remove(self) -> T {
        self.detach().read()
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: crate::depot::raw::Count>
    Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C>
{
    pub(in crate::depot::queue) fn detach(
        self,
    ) -> Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C, false> {
        // SAFETY: the original occupied slot retains this initialized hook and root.
        let hook = &unsafe { self.core.block.metadata.add(self.index.get()).as_ref() }.hook;
        unsafe { hook.unlink(&*self.core, self.index) };
        Slot {
            core: self.core,
            index: self.index,
        }
    }

    /// Appends this initialized slot to the destination without retiring its key.
    pub fn move_back(self, lane: Index<N>) {
        // SAFETY: this occupied row and admitted lane belong to the same root.
        let hook = &unsafe { self.core.block.metadata.add(self.index.get()).as_ref() }.hook;
        let endpoint = unsafe { NonZero::new_unchecked(u32::MAX - lane.index() as u32) };
        unsafe {
            hook.unlink(&*self.core, self.index);
            hook.push::<false, _>(&*self.core, endpoint, self.index);
        }
    }

    pub fn take(
        self,
        lane: Index<N>,
    ) -> (
        T,
        slab::Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C, phase::Restore<N>>,
    ) {
        let (value, slot) = self.detach().into_spare();
        (value, slot.into_phase(phase::Restore(lane)))
    }
    pub fn remove(self) -> T {
        self.detach().read()
    }
}

impl<
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
    const LINKED: bool,
> ops::Deref for Slot<'_, T, Tag, MAX, H, N, C, LINKED>
{
    type Target = slab::Slab<T, Tag, MAX, H, N, C>;
    fn deref(&self) -> &Self::Target {
        self.core
    }
}

const _: () = {
    assert!(mem::size_of::<Slot<'_, (), (), 1, tagged::raw::Hook, 2>>() == 2 * mem::size_of::<usize>());
    assert!(
        mem::size_of::<Option<Slot<'_, (), (), 1, tagged::raw::Hook, 2>>>()
            == 2 * mem::size_of::<usize>()
    );
};

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
> AsRef<T> for Slot<'a, T, Tag, MAX, H, N, C>
{
    fn as_ref(&self) -> &T {
        unsafe { (&*self.value()).assume_init_ref() }
    }
}

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
> AsMut<T> for Slot<'a, T, Tag, MAX, H, N, C>
{
    fn as_mut(&mut self) -> &mut T {
        unsafe { (&mut *self.value()).assume_init_mut() }
    }
}
