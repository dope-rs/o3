use std::cell::Cell;

use o3::{
    alloc,
    depot::{
        self,
        arena::slab::key,
        array::Index,
        queue::{indexed::slab::Slab, links, tagged},
    },
};

use crate::common::depot::index::capacity::Count;

#[derive(Debug)]
pub enum Tag {}

pub const READY: Index<2> = Index::at::<0>();
pub const WAITING: Index<2> = Index::at::<1>();
pub mod layout;

pub enum Domain {}

type Lanes<V, const MAX: u32, Tag, C> = Slab<V, Tag, MAX, tagged::raw::Hook, 2, C>;

impl Domain {
    pub fn try_lanes<T, const MAX: u32, const N: u32>()
    -> Result<Lanes<usize, MAX, T, Count<N>>, alloc::Error> {
        Slab::try_from(Count::<N>::FULL)
    }

    pub fn enqueue<V, const MAX: u32, T, C: depot::raw::Count>(
        queue: &mut Lanes<V, MAX, T, C>,
        lane: Index<2>,
        value: V,
    ) -> Option<key::Handle<T, MAX, links::Index>> {
        Some(queue.vacant()?.select(lane).insert(value).key())
    }
}

#[derive(Debug)]
pub struct Value<'a> {
    pub id: usize,
    pub dropped: &'a Cell<Option<usize>>,
}

impl Drop for Value<'_> {
    fn drop(&mut self) {
        self.dropped.set(
            self.dropped
                .get()
                .and_then(|count| count.checked_add(self.id)),
        );
    }
}
