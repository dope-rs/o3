use crate::base::num;
use crate::depot::{
    arena::slab::{
        self, entries,
        external::{self, PinnedCore, Stamped},
    },
    queue::links,
};
use crate::mem::slot;
use std::{marker, mem::ManuallyDrop, pin::Pin, ptr};

pub struct Anchored<'a, T, G: num::Step, Tag = ()> {
    pub(in crate::depot::arena::slab::external) entry:
        external::Entry<'a, T, G, entries::Exclusive<true>, 1, true, false, slab::Lazy>,
    pub(in crate::depot::arena::slab::external) tag: marker::PhantomData<fn() -> Tag>,
}

type Retirement<'a, T, G> =
    slab::raw::Retirement<'a, Stamped<T, G>, 1, entries::Exclusive<true>, 1, slab::Lazy, true>;

impl<'a, T, G: num::Step, Tag> Anchored<'a, T, G, Tag> {
    pub(in crate::depot::arena::slab::external) fn parts(
        owner: Pin<&'a mut external::Pinned<T, G, Tag>>,
    ) -> (&'a PinnedCore<T, G>, &'a mut Option<G>) {
        // SAFETY: only next is mutably borrowed; the pinned slot plane stays at its original address.
        let owner = unsafe { owner.get_unchecked_mut() };
        (&owner.core, &mut owner.next)
    }

    pub(in crate::depot) fn core(&self) -> &PinnedCore<T, G> {
        self.entry.core()
    }

    pub(in crate::depot::arena::slab::external) fn at(
        core: &'a PinnedCore<T, G>,
        raw: u32,
    ) -> Self {
        // SAFETY: the proof retained this live slot in the pinned core at its original address.
        let entry = unsafe { slab::raw::Entry::new(core, links::Index::new_raw(raw)) };
        Self {
            entry,
            tag: marker::PhantomData,
        }
    }
}

impl<T, G: num::Step> Anchored<'_, T, G> {
    pub(in crate::depot::arena::slab::external) fn read<const N: usize>(
        core: &'_ slab::raw::Core<Stamped<T, G>, 1, entries::Exclusive<true>, N>,
        index: links::Index,
    ) -> &T {
        // SAFETY: the initialized proof names this live stamped value in the same core.
        &unsafe { core.read(index) }.value
    }

    pub(in crate::depot::arena::slab::external) fn occupied<K, const N: usize>(
        core: &'_ slab::raw::Core<Stamped<T, G>, 1, entries::Exclusive<true>, N>,
        index: links::Index,
    ) -> external::Occupied<'_, T, G, K, entries::Exclusive<true>, N> {
        // SAFETY: the consuming proof names this live slot in the same exclusive core.
        let position = unsafe { slab::raw::Position::new(core, index) };
        external::Occupied(slab::raw::Occupied::new(position))
    }
}

impl<'a, T, G: num::Step, Tag> Anchored<'a, T, G, Tag> {
    pub fn index(&self) -> links::Index {
        self.entry.index()
    }

    pub fn value(&mut self) -> Pin<&mut T> {
        // SAFETY: this initialized stamp stays pinned under the original owner loan.
        unsafe { Pin::new_unchecked(&mut self.entry.value_mut().value) }
    }

    pub fn into_value(self) -> Pin<&'a mut T> {
        // SAFETY: the original exclusive pinned owner loan outlives this projection.
        unsafe { Pin::new_unchecked(&mut self.entry.into_mut().value) }
    }

    pub fn as_mut_ptr(&mut self) -> *mut T {
        Retirement::payload(self.entry.slot())
    }

    pub fn retire(self) -> Retirement<'a, T, G> {
        Retirement::new(&slab::raw::Position::recover(self.entry))
    }

    pub fn discard(self) {
        self.entry.issue();
    }
}

/// A detached physical reservation whose drop destroys the payload while it is initialized.
pub struct Withdrawn<'a, T, G: num::Step, const N: usize> {
    entry: external::Entry<'a, T, G, entries::Exclusive<true>, N, false, true>,
}

impl<'a, T, G: num::Step, const N: usize> Withdrawn<'a, T, G, N> {
    pub(in crate::depot::arena::slab::external) fn new<Tag>(
        owner: external::Occupied<'a, T, G, Tag, entries::Exclusive<true>, N>,
    ) -> Self {
        Self {
            entry: owner.0.entry.withdraw(),
        }
    }

    pub fn get_mut(&mut self) -> &mut T {
        // SAFETY: the detached value is initialized and exclusively held.
        unsafe { &mut (*self.entry.slot().value_ptr()).value }
    }

    pub fn split<R>(self, take: impl FnOnce(super::Placed<'_, T, ()>) -> R) -> R {
        let this = ManuallyDrop::new(self);
        // SAFETY: the retained entry moves exactly once; the old destruction is disarmed.
        let mut held = unsafe { ptr::read(&this.entry) };
        let value = slot::Vacant::new(Stamped::fields(held.uninit()).0);
        take(unsafe { slot::raw::Guard::assume_init(value) })
    }
}

impl<T, G: num::Step, const N: usize> Drop for Withdrawn<'_, T, G, N> {
    fn drop(&mut self) {
        // SAFETY: this phase owns the initialized stamp's destruction before physical reuse.
        unsafe { self.entry.slot().drop_value() };
    }
}
