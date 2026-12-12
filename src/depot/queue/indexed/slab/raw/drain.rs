use std::num;

use crate::{
    depot::{
        self,
        array::Index,
        queue::{
            indexed::slab::{Slab, phase},
            links, tagged,
        },
    },
    mem::slot,
};

#[must_use = "dropping a drain discards the rows it still owns"]
pub struct Drain<'a, T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count> {
    core: &'a mut Slab<T, Tag, MAX, tagged::raw::Hook, N, C>,
    next: Option<links::Index>,
    endpoint: num::NonZero<u32>,
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count>
    Drain<'a, T, Tag, MAX, N, C>
{
    pub(in crate::depot::queue::indexed::slab) fn take(
        core: &'a mut Slab<T, Tag, MAX, tagged::raw::Hook, N, C>,
        lane: Index<N>,
    ) -> Self {
        let head = lane.get(core.block.heads());
        let next = head.first();
        head.set_first(None);
        head.set_last(None);
        Self {
            core,
            next,
            endpoint: links::Index::from(lane.position()).endpoint(),
        }
    }

    pub fn next_entry(&mut self) -> Option<slot::Occupied<'_, T>> {
        let index = self.next?;
        let hook = unsafe { depot::raw::TagStore::hook(&*self.core, index) };
        self.next = unsafe { hook.shift(&*self.core, self.endpoint) };
        let value = unsafe { self.core.block.value(index) };
        unsafe { self.core.block.state_mut() }.len -= 1;
        unsafe { self.core.block.release::<phase::Issued>(index) };
        Some(unsafe { slot::raw::Adopt::occupied(value.cast::<T>()) })
    }
}

impl<T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count> Drop
    for Drain<'_, T, Tag, MAX, N, C>
{
    fn drop(&mut self) {
        while self.next_entry().is_some() {}
    }
}

const _: () = {
    assert!(size_of::<Drain<'_, (), (), 1, 2, depot::capacity::Count>>() == 2 * size_of::<usize>());
};
