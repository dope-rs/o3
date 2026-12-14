use std::mem;

use crate::depot::{
    self,
    arena::linked::{self, fifo::ends},
    array, capacity,
    queue::pool::Front,
};
use crate::mem::credit;

/// Exclusive access to one exact FIFO lane and its state.
pub struct Lane<'a, T, S = (), const TRACK: bool = true> {
    pub(in crate::depot::queue::pool) store: &'a linked::raw::Store<T>,
    pub(in crate::depot::queue::pool) slot: &'a mut crate::depot::raw::QueueSlot<S>,
}

impl<'a, T, S, const TRACK: bool> Lane<'a, T, S, TRACK> {
    pub(in crate::depot::queue::pool) const fn new(
        store: &'a linked::raw::Store<T>,
        slot: &'a mut crate::depot::raw::QueueSlot<S>,
    ) -> Self {
        Self { store, slot }
    }

    pub const fn count(&self) -> capacity::Count {
        self.slot.queue.count()
    }

    pub const fn is_empty(&self) -> bool {
        self.slot.queue.is_empty()
    }

    pub(crate) fn split(
        self,
    ) -> (
        &'a mut S,
        &'a linked::raw::Store<T>,
        &'a ends::Exclusive<linked::raw::Index>,
    ) {
        (&mut self.slot.state, self.store, &self.slot.queue.links)
    }

    pub fn into_state(self) -> &'a mut S {
        &mut self.slot.state
    }

    /// Reborrows this admitted lane without repeating its owner lookup.
    pub fn borrow_mut(&mut self) -> Lane<'_, T, S, TRACK> {
        Lane::new(self.store, self.slot)
    }

    pub fn front_mut(&mut self) -> Option<Front<'_, T, S, TRACK>> {
        Front::new(self.borrow_mut())
    }

    pub fn pop_front(&mut self) -> Option<T> {
        Some(self.front_mut()?.pop())
    }

    /// Removes every value, returning each slot before destroying its payload.
    pub fn clear(&mut self) {
        while self.pop_front().is_some() {}
    }
}

impl<'a, T, S> Lane<'a, T, S> {
    pub fn into_single(self) -> Result<Front<'a, T, S>, Self> {
        if self.count().get() != 1 {
            return Err(self);
        }
        let index = self.slot.queue.links.head_raw();
        // SAFETY: this exclusive counted lane owns exactly one initialized head.
        let head = unsafe { depot::raw::Proof::initialized((self, index)) };
        Ok(Front::from_source(head))
    }

    fn bound(self) -> linked::raw::Bound<'a, T> {
        unsafe { linked::raw::Bound::new(&mut self.slot.queue, self.store) }
    }

    /// Reserves one exact slot until insertion or cancellation.
    pub fn vacant(&mut self) -> Option<linked::raw::Vacant<T, linked::raw::Bound<'_, T>>> {
        linked::raw::Vacant::try_new(self.borrow_mut().bound())
    }

    /// Appends the unread array suffix. A shortage leaves both owners unchanged.
    pub fn try_extend<const N: usize>(
        self,
        source: &mut array::IntoIter<impl Into<T>, N>,
    ) -> Result<(), credit::Error> {
        linked::raw::Reserve::try_extend(self.bound(), source)
    }

    pub fn try_reserve(
        self,
        count: capacity::Count,
    ) -> Result<linked::raw::Reserve<T, linked::raw::Bound<'a, T>>, credit::Error> {
        linked::raw::Reserve::try_new(self.bound(), count)
    }
}

const _: () = {
    assert!(mem::size_of::<Lane<'static, u64>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<crate::depot::raw::QueueSlot<()>>() == 3 * mem::size_of::<u32>());
};
