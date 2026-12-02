use std::{mem, num::NonZero, ops, ptr};

use slab::phase;

use crate::depot::{array::Index, queue::links};

use crate::depot::{
    arena::slab::key,
    capacity,
    queue::{indexed::slab, tagged},
};

/// An unpublished slot retaining its exact cancellation duty.
#[must_use]
pub struct Vacant<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    H: crate::depot::raw::IndexedHook = links::Hook,
    const N: usize = 0,
    C: crate::depot::raw::Count = capacity::Count,
    P: phase::State = phase::Vacant,
> {
    pub(in crate::depot) core: &'a mut slab::Slab<T, Tag, MAX, H, N, C>,
    pub(in crate::depot) index: links::Index,
    pub(in crate::depot) phase: P,
}

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
    P: phase::State,
> Vacant<'a, T, Tag, MAX, H, N, C, P>
{
    pub(in crate::depot) fn value(&self) -> *mut mem::MaybeUninit<T> {
        // SAFETY: this reservation retains its allocated, unpublished payload cell.
        unsafe { self.core.block.value(self.index) }
    }

    pub(in crate::depot) fn handle(&self) -> key::Handle<Tag, MAX, true> {
        // SAFETY: reservation initializes this exact metadata cell and generation.
        unsafe { self.core.block.key(self.index) }
    }

    pub(in crate::depot) fn into_phase<Q: phase::State>(
        self,
        phase: Q,
    ) -> Vacant<'a, T, Tag, MAX, H, N, C, Q> {
        let (core, index) = self.into_owner();
        Vacant { core, index, phase }
    }

    pub(in crate::depot) fn into_owner(
        self,
    ) -> (&'a mut slab::Slab<T, Tag, MAX, H, N, C>, links::Index) {
        let this = mem::ManuallyDrop::new(self);
        // SAFETY: the consuming caller receives this sole reservation and its return duty.
        (unsafe { ptr::read(&this.core) }, this.index)
    }

    fn write(&mut self, value: T) {
        // SAFETY: no published value occupies this exclusively retained payload cell.
        unsafe { self.value().write(mem::MaybeUninit::new(value)) };
    }
}

impl<'a, T, Tag, const MAX: u32, C: crate::depot::raw::Count>
    Vacant<'a, T, Tag, MAX, links::Hook, 0, C>
{
    pub fn key(
        self,
    ) -> (
        key::Handle<Tag, MAX, true>,
        Vacant<'a, T, Tag, MAX, links::Hook, 0, C, phase::Issued>,
    ) {
        let key = self.handle();
        (key, self.into_phase(phase::Issued))
    }

    pub fn fill(self, value: T) {
        let _ = self.insert(value);
    }
}

impl<'a, T, Tag, const MAX: u32, C: crate::depot::raw::Count, P: phase::State>
    Vacant<'a, T, Tag, MAX, links::Hook, 0, C, P>
{
    pub fn insert(mut self, value: T) -> slab::Slot<'a, T, Tag, MAX, links::Hook, 0, C> {
        self.write(value);
        let (core, index) = self.into_owner();
        // SAFETY: the initialized reservation retains its detached metadata and exact chain.
        unsafe {
            core.block.state_mut().len += 1;
            let hook = crate::depot::raw::Hooks::hook_raw(&core.block, index);
            core.chain.link_back(&core.block, index, hook);
        }
        slab::Slot { core, index }
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: crate::depot::raw::Count>
    Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C>
{
    pub fn select(
        self,
        lane: Index<N>,
    ) -> Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C, phase::Target<N>> {
        self.into_phase(phase::Target(lane))
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: crate::depot::raw::Count, P: phase::State>
    Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C, P>
{
    /// # Safety
    /// This exact unpublished payload has been initialized once.
    unsafe fn publish<const FRONT: bool>(
        self,
        lane: Index<N>,
    ) -> slab::Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C> {
        let (core, index) = self.into_owner();
        // SAFETY: the initialized reservation and admitted lane share this original root.
        unsafe { core.block.state_mut() }.len += 1;
        let hook = &unsafe { core.block.metadata.add(index.get()).as_ref() }.hook;
        let endpoint = unsafe { NonZero::new_unchecked(u32::MAX - lane.index() as u32) };
        unsafe { hook.push::<FRONT, _>(&*core, endpoint, index) };
        slab::Slot { core, index }
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: crate::depot::raw::Count>
    Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C, phase::Target<N>>
{
    pub fn insert(mut self, value: T) -> slab::Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C> {
        self.write(value);
        // SAFETY: this exact target payload was initialized above.
        unsafe { self.assume_init() }
    }

    /// # Safety
    /// This exact selected payload has been initialized once.
    pub(in crate::depot) unsafe fn assume_init(
        self,
    ) -> slab::Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C> {
        let lane = self.phase.0;
        unsafe { self.publish::<false>(lane) }
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: crate::depot::raw::Count>
    Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C, phase::Restore<N>>
{
    pub fn restore(mut self, value: T) {
        self.write(value);
        let lane = self.phase.0;
        // SAFETY: the same generation and exact selected payload are initialized above.
        let _ = unsafe { self.publish::<true>(lane) };
    }
}

impl<
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
    P: phase::State,
> Drop for Vacant<'_, T, Tag, MAX, H, N, C, P>
{
    fn drop(&mut self) {
        // SAFETY: cancellation retains this unpublished metadata slot and its sole return right.
        unsafe {
            if P::RETIRE {
                self.core.block.release::<true>(self.index);
            } else {
                self.core.block.release::<false>(self.index);
            }
        }
    }
}

impl<
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
    P: phase::State,
> ops::Deref for Vacant<'_, T, Tag, MAX, H, N, C, P>
{
    type Target = slab::Slab<T, Tag, MAX, H, N, C>;
    fn deref(&self) -> &Self::Target {
        self.core
    }
}

const _: () = {
    assert!(
        mem::size_of::<Vacant<'_, (), (), 1, tagged::raw::Hook, 2, capacity::Count, phase::Restore<2>>>(
        ) == 2 * mem::size_of::<usize>()
    );
};
