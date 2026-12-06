use std::mem;

use pool::Missing;

use crate::depot::{
    capacity,
    queue::{links, pool},
};

/// Owns a fixed index domain of persistent FIFO lanes.
pub struct Lanes<T, S = (), const TRACK: bool = true> {
    pub(in crate::depot) block: crate::depot::raw::QueueBlock<T, S>,
}

impl<T, S, const TRACK: bool> Lanes<T, S, TRACK> {
    pub fn try_new(plan: pool::Plan) -> Result<Self, crate::alloc::Error>
    where
        S: Default,
    {
        Self::try_from_fn(plan, |_lane| S::default())
    }

    /// Initializes each persistent lane's state from its exact index.
    pub fn try_from_fn(
        plan: pool::Plan,
        init: impl FnMut(links::Index) -> S,
    ) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            block: crate::depot::raw::QueueBlock::try_with(plan.slots, plan.lanes, init)?,
        })
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub const fn len(&self) -> usize {
        self.block.count().get()
    }

    pub const fn capacity(&self) -> usize {
        self.block.store.capacity().len()
    }

    pub fn get(&self, index: usize) -> Option<pool::View<'_, T, S, TRACK>> {
        let slot = self.block.slots().get(index)?;
        Some(pool::View::new(&self.block.store, slot))
    }

    pub fn try_bind(&self, index: usize) -> Result<pool::View<'_, T, S, TRACK>, Missing> {
        self.get(index).ok_or(Missing {
            index,
            lanes: self.len(),
        })
    }

    pub fn get_mut(&mut self, index: usize) -> Option<pool::raw::Lane<'_, T, S, TRACK>> {
        let (store, slots) = self.block.split();
        Some(pool::raw::Lane::new(store, slots.get_mut(index)?))
    }

    /// Borrows every initialized lane from this exact owner once.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = pool::raw::Lane<'_, T, S, TRACK>> {
        let (store, slots) = self.block.split();
        slots
            .iter_mut()
            .map(move |slot| pool::raw::Lane::new(store, slot))
    }

    pub fn try_bind_mut(
        &mut self,
        index: usize,
    ) -> Result<pool::raw::Lane<'_, T, S, TRACK>, Missing> {
        let lanes = self.len();
        self.get_mut(index).ok_or(Missing { index, lanes })
    }
}

impl<T, S> Lanes<T, S> {
    /// Checks this exact store without reserving slots.
    pub fn check(&self, count: capacity::Count) -> Result<(), capacity::Shortage> {
        self.block.store.check(count)
    }

    pub fn available(&self) -> usize {
        self.block.store.available()
    }
}

const _: () = {
    assert!(mem::size_of::<Lanes<u64>>() == 5 * mem::size_of::<usize>());
};
