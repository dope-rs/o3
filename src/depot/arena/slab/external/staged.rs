use crate::base::num;
use crate::depot::arena::slab;
use std::marker;

use crate::depot::arena::slab::{entries, external};

/// An initialized stamped value whose identity remains unpublished.
pub struct Staged<
    'a,
    T,
    G: num::Step,
    Tag = (),
    M: entries::Mode = entries::Exclusive<true>,
    const N: usize = 1,
> {
    entry: slab::raw::Entry<'a, external::Stamped<T, G>, 1, M, N, slab::Heap, true, true>,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, G: num::Step, Tag, M: entries::Mode, const N: usize> Staged<'a, T, G, Tag, M, N> {
    pub(in crate::depot::arena::slab) fn new(
        entry: slab::raw::Entry<'a, external::Stamped<T, G>, 1, M, N, slab::Heap, true, true>,
    ) -> Self {
        Self {
            entry,
            tag: marker::PhantomData,
        }
    }

    pub fn publish(self) {
        self.entry.commit();
    }

    pub fn get_mut(&mut self) -> &mut T {
        &mut self.entry.value_mut().value
    }
}

impl<'a, T, G: num::Step, Tag, const N: usize> Staged<'a, T, G, Tag, entries::Exclusive<true>, N> {
    pub fn commit(self) -> external::Occupied<'a, T, G, Tag, entries::Exclusive<true>, N> {
        external::Occupied::new(self.entry.commit())
    }

    pub fn get(&self) -> &T {
        &self.entry.value().value
    }

    pub fn reject(self) -> T {
        self.commit().remove()
    }
}
