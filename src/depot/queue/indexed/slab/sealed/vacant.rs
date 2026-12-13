use std::{mem, ptr};

use crate::depot::{
    self,
    arena::slab::key,
    array::Index,
    capacity,
    queue::{
        indexed::slab::{Slab, Slot, phase},
        links, tagged,
    },
};

/// An unpublished slot retaining its exact cancellation duty.
#[must_use]
pub struct Vacant<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    H: depot::raw::IndexedHook = links::Hook,
    const N: usize = 0,
    C: depot::raw::Count = capacity::Count,
    P: phase::State = phase::Vacant,
> {
    pub(in crate::depot::queue) core: &'a mut Slab<T, Tag, MAX, H, N, C>,
    pub(in crate::depot::queue) index: links::Index,
    pub(in crate::depot::queue) phase: P,
}

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: depot::raw::IndexedHook,
    const N: usize,
    C: depot::raw::Count,
    P: phase::State,
> Vacant<'a, T, Tag, MAX, H, N, C, P>
{
    pub(super) fn release(slot: Slot<'a, T, Tag, MAX, H, N, C, false>, phase: P) -> Self {
        let Slot { core, index } = slot;
        // SAFETY: the detached row leaves the occupied count exactly once.
        unsafe { core.block.state_mut() }.len -= 1;
        Self { core, index, phase }
    }

    pub(super) fn extract(slot: Slot<'a, T, Tag, MAX, H, N, C, false>, phase: P) -> (T, Self) {
        // SAFETY: the detached owner transfers its initialized payload to the caller.
        let value = unsafe { slot.value().cast::<T>().read() };
        (value, Self::release(slot, phase))
    }

    pub(in crate::depot::queue) fn handle(&self) -> key::Handle<Tag, MAX, links::Index> {
        // SAFETY: the reserved row retains initialized metadata and its generation.
        unsafe { self.core.block.key(self.index) }
    }

    pub(in crate::depot::queue) fn into_owner(
        self,
    ) -> (&'a mut Slab<T, Tag, MAX, H, N, C>, links::Index) {
        let this = mem::ManuallyDrop::new(self);
        // SAFETY: the consuming transition transfers the exclusive loan and release duty.
        (unsafe { ptr::read(&this.core) }, this.index)
    }

    fn write(self, value: T) -> (&'a mut Slab<T, Tag, MAX, H, N, C>, links::Index) {
        // SAFETY: this exclusive vacancy owns the uninitialized destination.
        unsafe { self.core.block.value(self.index).cast::<T>().write(value) };
        self.into_owner()
    }
}

impl<'a, T, Tag, const MAX: u32, H: depot::raw::IndexedHook, const N: usize, C: depot::raw::Count>
    Vacant<'a, T, Tag, MAX, H, N, C>
{
    fn into_phase<Q: phase::State>(self, phase: Q) -> Vacant<'a, T, Tag, MAX, H, N, C, Q> {
        let (core, index) = self.into_owner();
        Vacant { core, index, phase }
    }
}

type Issuance<'a, T, Tag, const MAX: u32, C> = (
    key::Handle<Tag, MAX, links::Index>,
    Vacant<'a, T, Tag, MAX, links::Hook, 0, C, phase::Issued>,
);

impl<'a, T, Tag, const MAX: u32, C: depot::raw::Count> Vacant<'a, T, Tag, MAX, links::Hook, 0, C> {
    pub fn key(self) -> Issuance<'a, T, Tag, MAX, C> {
        (self.handle(), self.into_phase(phase::Issued))
    }

    pub fn fill(self, value: T) {
        let _ = self.insert(value);
    }
}

impl<'a, T, Tag, const MAX: u32, C: depot::raw::Count, P: phase::State>
    Vacant<'a, T, Tag, MAX, links::Hook, 0, C, P>
{
    pub fn insert(self, value: T) -> Slot<'a, T, Tag, MAX, links::Hook, 0, C> {
        let (core, index) = self.write(value);
        // SAFETY: the initialized reservation retains its detached hook and chain.
        unsafe {
            depot::raw::Hooks::chain_push(&core.block, &core.chain, index);
            core.block.state_mut().len += 1;
        }
        Slot { core, index }
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count>
    Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C>
{
    /// # Safety
    /// The first index and each remaining index own distinct initialized reservations.
    pub(in crate::depot::queue) unsafe fn publish<const FRONT: bool>(
        core: &mut Slab<T, Tag, MAX, tagged::raw::Hook, N, C>,
        lane: Index<N>,
        first: links::Index,
        rest: &[links::Index],
    ) -> links::Index {
        let hook = unsafe { depot::raw::TagStore::hook(core, first) };
        let endpoint = links::Index::from(lane.position()).endpoint();
        let last = unsafe { hook.link::<FRONT, _>(core, endpoint, first, rest) };
        unsafe { core.block.state_mut() }.len += 1 + rest.len() as u32;
        last
    }

    pub fn select(
        self,
        lane: Index<N>,
    ) -> Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C, phase::Target<N>> {
        self.into_phase(phase::Target(lane))
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count, P: phase::State>
    Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C, P>
{
    fn install<const FRONT: bool>(
        self,
        lane: Index<N>,
        value: T,
    ) -> Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C> {
        let (core, index) = self.write(value);
        unsafe { Vacant::publish::<FRONT>(core, lane, index, &[]) };
        Slot { core, index }
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count>
    Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C, phase::Target<N>>
{
    pub fn insert(self, value: T) -> Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C> {
        let lane = self.phase.0;
        self.install::<false>(lane, value)
    }
}

impl<T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count>
    Vacant<'_, T, Tag, MAX, tagged::raw::Hook, N, C, phase::Restore<N>>
{
    pub fn restore(self, value: T) {
        let lane = self.phase.0;
        let _ = self.install::<true>(lane, value);
    }
}

impl<
    T,
    Tag,
    const MAX: u32,
    H: depot::raw::IndexedHook,
    const N: usize,
    C: depot::raw::Count,
    P: phase::State,
> Drop for Vacant<'_, T, Tag, MAX, H, N, C, P>
{
    fn drop(&mut self) {
        // SAFETY: P retains this exact unpublished slot's cancellation duty.
        unsafe { self.core.block.release::<P>(self.index) };
    }
}
