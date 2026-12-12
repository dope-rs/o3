use std::mem;

use pool::Missing;

use crate::depot::{
    capacity,
    queue::pool,
};

/// Owns a fixed index domain of persistent FIFO lanes.
pub struct Lanes<T, S = (), const TRACK: bool = true> {
    pub(in crate::depot) block: crate::depot::raw::QueueBlock<T, S>,
}

impl<T, S, const TRACK: bool> Lanes<T, S, TRACK> {
    pub fn try_new(plan: pool::Plan) -> Result<Self, crate::alloc::Error>
    where
        S: crate::alloc::Blank,
    {
        Ok(Self {
            block: crate::depot::raw::QueueBlock::try_with(plan.slots, plan.lanes, |_lane| {
                S::BLANK
            })?,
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

    pub fn try_bind_mut(
        &mut self,
        index: usize,
    ) -> Result<pool::raw::Lane<'_, T, S, TRACK>, Missing> {
        let lanes = self.len();
        let (store, slots) = self.block.split();
        match slots.get_mut(index) {
            Some(slot) => Ok(pool::raw::Lane::new(store, slot)),
            None => Err(Missing { index, lanes }),
        }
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
