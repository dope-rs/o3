use crate::base::num;
use crate::depot::arena::slab;
use std::marker;

use crate::depot::arena::slab::{entries, external};

/// A physical reservation retaining an unspent logical identity.
#[must_use = "a slab vacancy grant must be reserved or released"]
pub struct Grant<'a, T, G: num::Step, Tag = (), const N: usize = 1> {
    pub(in crate::depot::arena::slab::external) entry: slab::raw::Entry<
        'a,
        external::Stamped<T, G>,
        1,
        entries::Exclusive<true>,
        N,
        slab::Heap,
        false,
        false,
    >,
    pub(in crate::depot::arena::slab::external) next: &'a mut Option<G>,
    pub(in crate::depot::arena::slab::external) generation: G,
    pub(in crate::depot::arena::slab::external) tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, G: num::Step, Tag, const N: usize> Grant<'a, T, G, Tag, N> {
    pub fn reserve(self) -> external::Vacant<'a, T, G, Tag, entries::Exclusive<true>, N> {
        *self.next = self.generation.next();
        external::Vacant::new(self.entry, self.generation)
    }
}
