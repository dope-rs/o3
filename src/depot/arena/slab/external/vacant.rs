use crate::base::num;
use crate::depot::arena::slab;
use crate::depot::arena::slab::external::shared;
use crate::depot::index::Initialized;
use std::marker;

use crate::depot::{
    arena::slab::{entries, external},
    queue::links,
};

/// A physical reservation with one already-issued logical identity.
pub struct Vacant<
    'a,
    T,
    G: num::Step,
    Tag = (),
    M: entries::Mode = entries::Exclusive<true>,
    const N: usize = 1,
> {
    entry: entries::Entry<'a, external::Stamped<T, G>, 1, M, N, slab::Heap, false, false>,
    generation: G,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, G: num::Step, Tag, M: entries::Mode, const N: usize> Vacant<'a, T, G, Tag, M, N> {
    pub(in crate::depot::arena::slab) fn new(
        entry: entries::Entry<'a, external::Stamped<T, G>, 1, M, N, slab::Heap, false, false>,
        epoch: G,
    ) -> Self {
        Self {
            entry,
            generation: epoch,
            tag: marker::PhantomData,
        }
    }

    pub fn key(&self) -> external::Key<G, Tag> {
        external::Key::new(self.entry.index().raw(), self.generation)
    }

    pub fn stage(self, value: T) -> external::Staged<'a, T, G, Tag, M, N> {
        let stamp = external::Stamped {
            generation: self.generation,
            value,
        };
        // SAFETY: the unpublished phase owns the installed stamped value's destruction.
        external::Staged::new(unsafe { self.entry.install(stamp).phase() })
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize> Vacant<'a, T, G, Tag, entries::Exclusive<true>, N> {
    pub fn commit(self, value: T) {
        self.stage(value).publish();
    }

    pub fn index(&self) -> links::Index {
        self.entry.index()
    }
}

impl<'a, T, G: num::Step, Tag> Vacant<'a, T, G, Tag, entries::Interior<true>> {
    pub fn allocated(
        proof: crate::depot::raw::Proof<
            (&'a shared::Storage<T, G, Tag>, u32),
            Initialized<entries::Allocated>,
        >,
    ) -> Result<Self, slab::Vacancy> {
        let (owner, index) = proof.into_inner();
        let epoch = owner.next.get().ok_or(slab::Vacancy::IdentityExhausted)?;
        // SAFETY: the original allocated proof retains this exact backing slot.
        let entry = unsafe { owner.inner.core.allocated(index) }.ok_or(slab::Vacancy::Full)?;
        owner.next.set(epoch.next());
        Ok(Self::new(entry, epoch))
    }

    pub fn insert(self, value: T) -> external::Key<G, Tag> {
        let key = self.key();
        self.stage(value).publish();
        key
    }
}
