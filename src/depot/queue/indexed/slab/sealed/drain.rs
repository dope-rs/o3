use std::num;

use crate::{
    depot::{
        self,
        queue::{
            indexed::slab::{Slab, Slot},
            links, tagged,
        },
    },
    mem::slot,
};

#[must_use = "dropping a drain discards the rows it still owns"]
pub struct Drain<'a, T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count> {
    pub(in crate::depot::queue::indexed::slab) core:
        &'a mut Slab<T, Tag, MAX, tagged::raw::Hook, N, C>,
    pub(in crate::depot::queue::indexed::slab) next: Option<links::Index>,
    pub(in crate::depot::queue::indexed::slab) endpoint: num::NonZero<u32>,
}

impl<'a, T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count>
    Drain<'a, T, Tag, MAX, N, C>
{
    pub(in crate::depot::queue) fn withdraw(
        row: Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C>,
    ) -> slot::Occupied<'a, T> {
        unsafe { row.hook().bypass(&*row.core) };
        Self::release(Slot {
            core: row.core,
            index: row.index,
        })
    }

    fn release(
        row: Slot<'a, T, Tag, MAX, tagged::raw::Hook, N, C, false>,
    ) -> slot::Occupied<'a, T> {
        let value = unsafe { slot::raw::Guard::occupied(row.value().cast::<T>()) };
        row.forget();
        value
    }

    pub fn next_entry(&mut self) -> Option<slot::Occupied<'_, T>> {
        let index = self.next?;
        let hook = unsafe { depot::raw::TagStore::hook(&*self.core, index) };
        self.next = unsafe { hook.shift(&*self.core, self.endpoint) };
        Some(Drain::release(Slot {
            core: self.core,
            index,
        }))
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
