use crate::base::num;
use crate::depot::arena::slab::external::errors;
use std::{cell, convert, marker};

use crate::depot::{
    arena::slab::{self, entries, external, lookup},
    capacity,
};

/// Interior-mutable storage with independent non-wrapping logical identities.
pub struct Storage<T, G: num::Step, Tag = ()> {
    pub(in crate::depot::arena::slab::external) core:
        entries::Core<external::Stamped<T, G>, 1, entries::Interior<true>>,
    tag: marker::PhantomData<fn() -> Tag>,
    pub(in crate::depot::arena::slab::external) next: cell::Cell<Option<G>>,
}

impl<T, G: num::Step, Tag> Storage<T, G, Tag> {
    pub fn try_new(cap: capacity::Count) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            core: entries::Core::try_new(cap)?,
            tag: marker::PhantomData,
            next: cell::Cell::new(Some(G::INITIAL)),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.core.len() == capacity::Count::EMPTY
    }

    pub fn vacancy_at(
        &self,
        index: u32,
    ) -> Result<external::Vacant<'_, T, G, Tag, entries::Interior<true>>, slab::Vacancy> {
        let epoch = self.next.get().ok_or(slab::Vacancy::IdentityExhausted)?;
        let entry = self.core.at(index).ok_or(slab::Vacancy::Full)?;
        self.next.set(epoch.next());
        Ok(external::Vacant::new(entry, epoch))
    }

    pub fn vacancy(
        &self,
    ) -> Result<external::Vacant<'_, T, G, Tag, entries::Interior<true>>, slab::Vacancy> {
        let epoch = self.next.get().ok_or(slab::Vacancy::IdentityExhausted)?;
        let entry = self.core.free().ok_or(slab::Vacancy::Full)?;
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
        Ok(external::Occupied::new(
            slab::raw::Position::stamped(
                key,
                slab::raw::Position::try_at(&self.core, key.index()),
            )?
            .take(),
        ))
    }

    pub fn try_entry_at(
        &self,
        index: u32,
    ) -> Result<
        external::Occupied<'_, T, G, Tag, entries::Interior<true>>,
        lookup::Error<(), convert::Infallible>,
    > {
        Ok(external::Occupied::new(
            slab::raw::Position::try_at(&self.core, index)?.take(),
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
