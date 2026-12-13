use std::mem;

use crate::{
    depot::{
        self,
        arena::linked::{self, fifo},
        index::Initialized,
        queue::pool,
    },
    mem::{Lease, lease, slot},
};

/// The retained lane owns its current initialized head until projection.
/// Head removal, replacement, or reclamation consumes this authority.
pub enum Head {}

/// A nonempty front bound to one exclusively borrowed lane.
pub struct Front<'a, T, S, const TRACK: bool = true> {
    lane: pool::Lane<'a, T, S, TRACK>,
    index: linked::raw::Index,
}

impl<'a, T, S, const TRACK: bool> Front<'a, T, S, TRACK> {
    pub fn new(lane: pool::Lane<'a, T, S, TRACK>) -> Option<Self> {
        let index = lane.slot.queue.links.head()?;
        Some(Self { lane, index })
    }

    /// Reuses this exact lane's retained live head identity without another lookup.
    pub fn from_source(
        source: depot::raw::Proof<
            (pool::Lane<'a, T, S, TRACK>, linked::raw::Index),
            Initialized<Head>,
        >,
    ) -> Self {
        let (lane, index) = source.into_inner();
        Self { lane, index }
    }

    pub fn get(&self) -> &T {
        // SAFETY: Front retains this initialized slot through its exact lane.
        unsafe { self.lane.store.value(self.index) }
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.parts_mut().0
    }

    /// Borrows the initialized front and its disjoint lane state together.
    pub fn parts_mut(&mut self) -> (&mut T, &mut S) {
        let value = unsafe { &mut *self.lane.store.value_ptr(self.index) };
        (value, &mut self.lane.slot.state)
    }

    fn head(&mut self) -> depot::raw::Front<'_, 'a, T, TRACK, fifo::Fifo> {
        unsafe { depot::raw::Front::new(self.lane.store, &mut self.lane.slot.queue, self.index) }
    }

    /// Consumes this front and retains its original lane for continued processing.
    pub fn take(mut self) -> (T, pool::Lane<'a, T, S, TRACK>) {
        (self.head().pop(), self.lane)
    }

    pub fn pop(self) -> T {
        self.take().0
    }

    /// Removes this front without reading or destroying its payload.
    pub fn forget(mut self) -> pool::Lane<'a, T, S, TRACK> {
        self.head().forget_ptr();
        self.lane
    }
}

impl<'a, T, S> Front<'a, T, S> {
    pub fn into_payload(mut self) -> slot::Occupied<'a, T> {
        let value = self.head().forget_ptr();
        // SAFETY: the original exclusive pool loan prevents reuse of this refunded
        // slot through the guard's last use. Its unpinned payload is still live.
        unsafe { slot::raw::Guard::occupied(value) }
    }

    /// Retains this exact slot while its front owner is transformed or returned.
    pub fn remove(self) -> Lease<linked::raw::Vacant<T, linked::raw::Bound<'a, T>>, lease::Open> {
        let lane = self.lane;
        // SAFETY: Front owns this initialized slot and its exact counted store and lane.
        let front = unsafe { depot::raw::Front::new(lane.store, &mut lane.slot.queue, self.index) };
        let (value, claim) = front.remove();
        Lease::open(claim, value)
    }
}

const _: () = {
    assert!(mem::size_of::<Front<'static, u64, ()>>() == 3 * mem::size_of::<usize>());
    assert!(
        mem::size_of::<Option<Front<'static, u64, ()>>>()
            == mem::size_of::<Front<'static, u64, ()>>()
    );
    assert!(
        mem::size_of::<(u64, pool::Lane<'static, u64>)>()
            == mem::size_of::<Front<'static, u64, ()>>()
    );
};
