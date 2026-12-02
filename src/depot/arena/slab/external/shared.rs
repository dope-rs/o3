use crate::base::num;
use crate::depot::arena::slab::external::errors;
use std::{cell, convert};

use crate::depot::{
    arena::slab::{self, entries, external, lookup},
    capacity,
};

/// Interior-mutable storage with independent non-wrapping logical identities.
pub struct Storage<T, G: num::Step, Tag = ()> {
    pub(in crate::depot::arena::slab::external) inner:
        slab::Cell<external::Stamped<T, G>, Tag, 1, true>,
    pub(in crate::depot::arena::slab::external) next: cell::Cell<Option<G>>,
}

impl<T, G: num::Step, Tag> Storage<T, G, Tag> {
    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            inner: slab::Cell::<external::Stamped<T, G>, Tag, 1, true>::try_new(cap)?,
            next: cell::Cell::new(Some(G::INITIAL)),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn vacancy_at(
        &self,
        index: u32,
    ) -> Result<external::Vacant<'_, T, G, Tag, entries::Interior<true>>, slab::Vacancy> {
        let epoch = self.next.get().ok_or(slab::Vacancy::IdentityExhausted)?;
        let entry = self.inner.core.at(index).ok_or(slab::Vacancy::Full)?;
        self.next.set(epoch.next());
        Ok(external::Vacant::new(entry, epoch))
    }

    pub fn vacancy(
        &self,
    ) -> Result<external::Vacant<'_, T, G, Tag, entries::Interior<true>>, slab::Vacancy> {
        let epoch = self.next.get().ok_or(slab::Vacancy::IdentityExhausted)?;
        let entry = self.inner.core.free().ok_or(slab::Vacancy::Full)?;
        self.next.set(epoch.next());
        Ok(external::Vacant::new(entry, epoch))
    }

    pub fn try_entry(
        &self,
        key: external::Key<G, Tag>,
    ) -> Result<
        external::Occupied<'_, T, G, Tag, entries::Interior<true>>,
        errors::Lookup<G, Tag, ()>,
    > {
        self.try_entry_at(key.index())
            .map_err(|cause| errors::Lookup::Physical { key, cause })?
            .try_key(key)
    }

    pub fn try_entry_at(
        &self,
        index: u32,
    ) -> Result<
        external::Occupied<'_, T, G, Tag, entries::Interior<true>>,
        lookup::Error<(), convert::Infallible>,
    > {
        Ok(external::Occupied::new(
            entries::Occupied::try_at(&self.inner.core, index)?.take(),
        ))
    }
}

const _: () = {
    assert!(
        size_of::<external::Occupied<'_, u64, crate::base::num::Epoch, (), entries::Interior<true>>>(
        ) == 2 * size_of::<usize>()
    );
    assert!(
        size_of::<
            Option<
                external::Occupied<'_, u64, crate::base::num::Epoch, (), entries::Interior<true>>,
            >,
        >() == 2 * size_of::<usize>()
    );
};
