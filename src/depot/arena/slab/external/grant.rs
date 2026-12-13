use crate::base::num;
use std::marker;

use crate::depot::{
    arena::slab::{
        self, entries,
        external::{self, Anchored, Stamped},
    },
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

    pub fn insert(mut self, value: T) -> (external::Key<G, Tag>, Anchored<'a, T, G, Tag>) {
        let index = self.entry.index();
        let (payload, epoch) = Stamped::fields(self.entry.uninit());
        payload.write(value);
        epoch.write(self.epoch);
        let entry = slab::Written(self.entry).publish::<false>();
        *self.next = self.epoch.next();
        (
            external::Key::new(index.raw(), self.epoch),
            Anchored {
                entry,
                tag: self.tag,
            },
        )
    }
}
