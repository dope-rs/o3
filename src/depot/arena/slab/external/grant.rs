use crate::base::num;
use std::{marker, mem::MaybeUninit};

use crate::depot::{
    self,
    arena::slab::{
        self, entries,
        external::{self, Anchored, Stamped},
    },
    index::Initialized,
    queue::links,
};

/// A physical reservation retaining an unspent logical identity.
#[must_use = "a slab vacancy grant must be reserved or released"]
pub struct Grant<'a, T, G: num::Step, Tag = (), const N: usize = 1, S: slab::Storage = slab::Heap> {
    entry: external::Entry<'a, T, G, entries::Exclusive<true>, N, false, false, S>,
    next: &'a mut Option<G>,
    epoch: G,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, G: num::Step, Tag, const N: usize, S: slab::Storage> Grant<'a, T, G, Tag, N, S> {
    pub(super) fn new(
        entry: external::Entry<'a, T, G, entries::Exclusive<true>, N, false, false, S>,
        next: &'a mut Option<G>,
        epoch: G,
    ) -> Self {
        Self {
            entry,
            next,
            epoch,
            tag: marker::PhantomData,
        }
    }

    pub(super) fn try_new(
        core: &'a slab::raw::Core<Stamped<T, G>, 1, entries::Exclusive<true>, N, S>,
        next: &'a mut Option<G>,
    ) -> Result<Self, slab::Vacancy> {
        let epoch = next.ok_or(slab::Vacancy::NoIdentity)?;
        let entry = core.free().ok_or(slab::Vacancy::Full)?;
        Ok(Self::new(entry, next, epoch))
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize> Grant<'a, T, G, Tag, N> {
    pub fn reserve(self) -> external::Vacant<'a, T, G, Tag, entries::Exclusive<true>, N> {
        *self.next = self.epoch.next();
        external::Vacant::new(self.entry, self.epoch)
    }
}

impl<'a, T, G: num::Step, Tag> Grant<'a, T, G, Tag, 1, slab::Lazy> {
    pub fn index(&self) -> links::Index {
        self.entry.index()
    }

    pub fn uninit(&mut self) -> &mut MaybeUninit<T> {
        Stamped::fields(self.entry.uninit()).0
    }

    pub fn insert(mut self, value: T) -> (external::Key<G, Tag>, Anchored<'a, T, G, Tag>) {
        self.uninit().write(value);
        Self::issue(slab::Written(self))
    }

    pub fn publish(
        proof: depot::raw::Proof<Self, Initialized<T>>,
    ) -> (external::Key<G, Tag>, Anchored<'a, T, G, Tag>) {
        Self::issue(slab::Written(proof.into_inner()))
    }

    fn issue(
        slab::Written(mut slot): slab::Written<Self>,
    ) -> (external::Key<G, Tag>, Anchored<'a, T, G, Tag>) {
        let index = slot.entry.index();
        Stamped::fields(slot.entry.uninit()).1.write(slot.epoch);
        let entry = slab::Written(slot.entry).publish::<false>();
        *slot.next = slot.epoch.next();
        (
            external::Key::new(index.raw(), slot.epoch),
            Anchored {
                entry,
                tag: slot.tag,
            },
        )
    }
}
