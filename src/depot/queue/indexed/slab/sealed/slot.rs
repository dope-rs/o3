use std::mem;

use crate::depot::{
    self,
    arena::slab::key,
    array::Index,
    capacity,
    queue::{
        indexed::slab::{Drain, Slab, Vacant, phase},
        links, tagged,
    },
};

/// An admitted slot retaining its owner and exact membership phase.
#[must_use]
pub struct Slot<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    H: depot::raw::IndexedHook = links::Hook,
    const N: usize = 0,
    C: depot::raw::Count = capacity::Count,
    const LINKED: bool = true,
> {
    pub(in crate::depot::queue::indexed::slab) core: &'a mut Slab<T, Tag, MAX, H, N, C>,
    pub(in crate::depot::queue::indexed::slab) index: links::Index,
}

impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: depot::raw::IndexedHook,
    const N: usize,
    C: depot::raw::Count,
    const LINKED: bool,
> Slot<'a, T, Tag, MAX, H, N, C, LINKED>
{
    pub(super) fn value(&self) -> *mut mem::MaybeUninit<T> {
        // SAFETY: both slot phases retain their initialized payload in this block.
        unsafe { self.core.block.value(self.index) }
    }
}

impl<'a, T, Tag, const MAX: u32, H: depot::raw::IndexedHook, const N: usize, C: depot::raw::Count>
    Slot<'a, T, Tag, MAX, H, N, C>
{
    pub(in crate::depot::queue) const fn index(&self) -> links::Index {
        self.index
    }

    pub fn key(&self) -> key::Handle<Tag, MAX, links::Index> {
        // SAFETY: the occupied row retains its generation in this owner.
        unsafe { self.core.block.key(self.index) }
    }

    pub fn into_mut(self) -> &'a mut T {
        // SAFETY: the consumed slot transfers its exclusive payload loan.
        unsafe { (&mut *self.value()).assume_init_mut() }
    }
}

impl<
    T,
    Tag,
    const MAX: u32,
    H: depot::raw::IndexedHook,
    const N: usize,
    C: depot::raw::Count,
    const LINKED: bool,
> AsRef<T> for Slot<'_, T, Tag, MAX, H, N, C, LINKED>
{
    fn as_ref(&self) -> &T {
        // SAFETY: either membership phase retains the initialized payload for this loan.
        unsafe { (&*self.value()).assume_init_ref() }
    }
}

impl<
    T,
    Tag,
    const MAX: u32,
    H: depot::raw::IndexedHook,
    const N: usize,
    C: depot::raw::Count,
    const LINKED: bool,
> AsMut<T> for Slot<'_, T, Tag, MAX, H, N, C, LINKED>
{
    fn as_mut(&mut self) -> &mut T {
        // SAFETY: this slot exclusively lends its initialized payload.
        unsafe { (&mut *self.value()).assume_init_mut() }
    }
}

impl<'a, T, Tag, const MAX: u32, H: depot::raw::IndexedHook, const N: usize, C: depot::raw::Count>
    Slot<'a, T, Tag, MAX, H, N, C, false>
{
    pub(in crate::depot::queue) fn into_spare(
        self,
    ) -> (T, Vacant<'a, T, Tag, MAX, H, N, C, phase::Issued>) {
        Vacant::extract(self, phase::Issued)
    }

    pub(in crate::depot::queue) fn forget(self) {
        drop(Vacant::release(self, phase::Issued));
    }

    pub(in crate::depot::queue) fn discard(self) {
        // SAFETY: finish destruction in place while the detached row is exclusively held.
        unsafe { self.value().cast::<T>().drop_in_place() };
        self.forget();
    }
}

impl<'a, T, Tag, const MAX: u32, C: depot::raw::Count> Slot<'a, T, Tag, MAX, links::Hook, 0, C> {
    pub(in crate::depot::queue) fn detach(self) -> Slot<'a, T, Tag, MAX, links::Hook, 0, C, false> {
        // SAFETY: the occupied row identifies this reciprocal FIFO member.
        unsafe {
            depot::raw::Hooks::detach::<false>(&self.core.block, &self.core.chain, self.index)
        }
        .idle();
        Slot {
            core: self.core,
            index: self.index,
        }
    }

    pub fn push_back(self) {
        // SAFETY: the retained hook belongs to this original chain.
        let hook = unsafe { depot::raw::Hooks::hook_raw(&self.core.block, self.index) };
        unsafe {
            self.core
                .chain
                .rotate(&self.core.block, self.index, hook, false)
        };
    }

    pub fn remove(self) -> T {
        // SAFETY: retirement immediately overwrites the detached hook.
        unsafe {
            depot::raw::Hooks::detach::<false>(&self.core.block, &self.core.chain, self.index)
        };
        Slot {
            core: self.core,
            index: self.index,
        }
        .into_spare()
        .0
    }
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count>
    Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C>
{
    pub(in crate::depot::queue) fn select<I, const M: usize>(
        core: &'a mut Slab<T, Tag, MAX, tagged::raw::Hook, N, C>,
        order: [(Index<N>, I); M],
    ) -> Option<(Index<N>, I, Self)> {
        for (lane, item) in order {
            if let Some(index) = lane.get(core.block.heads()).first() {
                return Some((lane, item, Self { core, index }));
            }
        }
        None
    }

    pub(super) fn hook(&self) -> &tagged::raw::Hook {
        unsafe { depot::raw::TagStore::hook(&*self.core, self.index) }
    }

    pub(in crate::depot::queue) fn detach(
        self,
    ) -> Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C, false> {
        // SAFETY: the exposed detached owner must mark this row idle in its original lane.
        unsafe { self.hook().unlink(&*self.core, self.index) };
        Slot {
            core: self.core,
            index: self.index,
        }
    }

    /// Appends this initialized slot to the destination without retiring its key.
    pub fn move_back(self, lane: Index<N>) {
        // SAFETY: relinking immediately replaces both words in the same hook.
        let hook = self.hook();
        let endpoint = links::Index::from(lane.position()).endpoint();
        unsafe {
            hook.bypass(&*self.core);
            hook.push::<false, _>(&*self.core, endpoint, self.index);
        }
    }

    pub fn take(
        self,
        lane: Index<N>,
    ) -> (
        T,
        Vacant<'a, T, Tag, MAX, tagged::raw::Hook, N, C, phase::Restore<N>>,
    ) {
        Vacant::extract(self.detach(), phase::Restore(lane))
    }

    pub fn remove(self) -> T {
        Drain::withdraw(self).take().0
    }
}

const _: () = {
    assert!(size_of::<Slot<'_, (), (), 1, tagged::raw::Hook, 2>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<Option<Slot<'_, (), (), 1, tagged::raw::Hook, 2>>>() == 2 * size_of::<usize>()
    );
    assert!(
        size_of::<Vacant<'_, (), (), 1, tagged::raw::Hook, 2, capacity::Count, phase::Restore<2>>>(
        ) == 2 * size_of::<usize>()
    );
};
