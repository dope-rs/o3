use std::mem;

use crate::{
    alloc,
    depot::{self, Bounds, index::Initialized, queue::pool},
};

/// Owns a fixed index domain of persistent FIFO lanes.
pub struct Lanes<T, S = (), const TRACK: bool = true> {
    block: depot::raw::QueueBlock<T, depot::raw::QueueSlot<S>>,
}

impl<T, S, const TRACK: bool> Lanes<T, S, TRACK> {
    pub fn try_new(plan: pool::Plan) -> Result<Self, alloc::Error>
    where
        S: alloc::Blank,
    {
        Ok(Self {
            block: depot::raw::QueueBlock::try_new(plan.slots, plan.lanes)?,
        })
    }

    pub(in crate::depot) const fn len(&self) -> usize {
        self.block.count().get()
    }

    pub const fn capacity(&self) -> usize {
        self.block.store().capacity().len()
    }

    pub fn try_bind_mut(&mut self, index: usize) -> Result<pool::Lane<'_, T, S, TRACK>, Bounds> {
        let (store, slots) = self.block.split();
        let capacity = slots.len();
        let slot = slots.get_mut(index).ok_or(Bounds { index, capacity })?;
        Ok(pool::Lane::new(store, slot))
    }
}

impl<T, S> Lanes<T, S> {
    pub fn available(&self) -> usize {
        self.block.store().available()
    }
}

unsafe impl<'a, T, S, const TRACK: bool> depot::raw::Project<usize> for &'a Lanes<T, S, TRACK> {
    type Output = pool::View<'a, T, S, TRACK>;

    fn project(live: depot::raw::Proof<(Self, usize), Initialized<()>>) -> Self::Output {
        let (owner, index) = live.into_inner();
        let slot = unsafe { owner.block.slots().get_unchecked(index) };
        pool::View::new(owner.block.store(), slot)
    }
}

unsafe impl<'a, T, S, const TRACK: bool> depot::raw::Project<usize> for &'a mut Lanes<T, S, TRACK> {
    type Output = pool::Lane<'a, T, S, TRACK>;

    fn project(live: depot::raw::Proof<(Self, usize), Initialized<()>>) -> Self::Output {
        let (owner, index) = live.into_inner();
        let (store, slots) = owner.block.split();
        pool::Lane::new(store, unsafe { slots.get_unchecked_mut(index) })
    }
}

const _: () = {
    assert!(mem::size_of::<Lanes<u64>>() == 5 * mem::size_of::<usize>());
};
