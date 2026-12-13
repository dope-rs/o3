use crate::depot::queue::{links::Index, round::Entry};
use crate::{
    base::marker::ThreadBound,
    depot::{self, queue::links},
};
use entry::Pick;
use planes::{Order, Topology};
use std::{
    alloc::Layout,
    marker::PhantomData,
    mem,
    ptr::{self, NonNull},
    slice,
};

pub(in crate::depot::queue::round) mod entry;
pub(in crate::depot::queue::round) mod plan;
mod planes;

#[derive(Clone, Copy, Debug)]
pub struct Rotation;

#[derive(Clone, Copy, Debug)]
pub struct Priority;

#[derive(Clone, Copy, Debug)]
pub struct Dual;

pub struct Position(links::Index);

pub trait Policy: planes::Sealed + Copy {
    const RANKED: bool;
    type Order: Order;
}

impl planes::Sealed for Rotation {}
impl planes::Sealed for Priority {}
impl planes::Sealed for Dual {}

impl Policy for Rotation {
    const RANKED: bool = false;
    type Order = Topology<0, 1>;
}

impl Policy for Priority {
    const RANKED: bool = true;
    type Order = Topology<1, 0>;
}

impl Policy for Dual {
    const RANKED: bool = true;
    type Order = Topology<1, 1>;
}

pub struct Table<T, P: Policy, S = ()> {
    values: NonNull<depot::raw::Node<T>>,
    layout: Layout,
    len: u32,
    order: P::Order,
    pending: links::raw::Cycle,
    state: S,
    thread: PhantomData<ThreadBound>,
}

impl<T, P: Policy, S> Table<T, P, S> {
    fn at(&self, index: Index, pick: Pick) -> Entry<'_, T, P, S> {
        Entry {
            table: self,
            index,
            pick,
        }
    }

    pub fn entry(&self, index: Index) -> Option<Entry<'_, T, P, S>> {
        (index.raw() < self.len).then_some(self.at(index, Pick::Pinned))
    }

    pub fn pick(&self, rotate: bool) -> Option<Entry<'_, T, P, S>> {
        if (!P::RANKED || rotate)
            && let Some(ring) = self.order.cycle()
        {
            return Some(self.at(ring.pick(None)?, Pick::Cycle));
        }
        Some(self.at(self.order.ranks()?.first()?, Pick::Rank))
    }

    pub fn pending(&self) -> Option<Entry<'_, T, P, S>> {
        Some(self.at(self.pending.first()?, Pick::Pinned))
    }
    pub fn values(&self) -> &[depot::raw::Node<T>] {
        unsafe { slice::from_raw_parts(self.values.as_ptr(), self.len as usize) }
    }

    pub const fn state(&self) -> &S {
        &self.state
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }
}

impl<T, P: Policy, S> Drop for Table<T, P, S> {
    fn drop(&mut self) {
        unsafe {
            if mem::needs_drop::<T>() {
                let rows = ptr::slice_from_raw_parts_mut(self.values.as_ptr(), self.len as usize);
                rows.drop_in_place();
            }
            crate::alloc::raw::Layout::deallocate(self.layout, self.values);
        }
    }
}
