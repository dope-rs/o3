use crate::base::num;
use std::{cell, marker};

use crate::depot::{
    arena::slab::{self, entries, external},
    capacity,
};

type Entry<'a, T, G, Tag> = external::Occupied<'a, T, G, Tag, entries::Interior<true>>;

/// Interior-mutable storage with independent non-wrapping logical identities.
pub struct Storage<T, G: num::Step, Tag = ()> {
    pub(in crate::depot::arena::slab::external) core:
        slab::raw::Core<external::Stamped<T, G>, 1, entries::Interior<true>>,
    tag: marker::PhantomData<fn() -> Tag>,
    pub(in crate::depot::arena::slab::external) next: cell::Cell<Option<G>>,
}

impl<T, G: num::Step, Tag> Storage<T, G, Tag> {
    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: slab::raw::Core::try_new(cap)?,
            tag: marker::PhantomData,
            next: cell::Cell::new(Some(G::INITIAL)),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.core.live.get() == capacity::Count::EMPTY
    }

    pub fn vacancy(
        &self,
    ) -> Result<external::Vacant<'_, T, G, Tag, entries::Interior<true>>, slab::Vacancy> {
        let epoch = self.next.get().ok_or(slab::Vacancy::IdentityExhausted)?;
        let entry = self.core.free().ok_or(slab::Vacancy::Full)?;
        self.next.set(epoch.next());
        Ok(external::Vacant::new(entry, epoch))
    }
}

const _: () = {
    assert!(size_of::<Entry<'_, u64, num::Epoch, ()>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<Entry<'_, u64, num::Epoch, ()>>>() == 2 * size_of::<usize>());
};
