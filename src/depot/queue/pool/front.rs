use std::mem;

use crate::{
    depot::{arena::linked, index::Initialized, queue::pool},
    mem::{Lease, lease},
};

/// A nonempty front bound to one exclusively borrowed lane.
pub struct Front<'a, T, S, const TRACK: bool = true> {
    lane: pool::raw::Lane<'a, T, S, TRACK>,
    index: linked::raw::Index,
}

impl<'a, T, S, const TRACK: bool> Front<'a, T, S, TRACK> {
    /// Reuses this exact lane's retained live head identity without another lookup.
    pub fn from_source(
        source: crate::depot::raw::Proof<
            (pool::raw::Lane<'a, T, S, TRACK>, linked::raw::Index),
            Initialized<pool::Head>,
        >,
    ) -> Self {
        let (lane, index) = source.into_inner();
        Self { lane, index }
    }

    /// Retains the admitted lane and its compact current head identity.
    pub fn into_parts(self) -> (pool::raw::Lane<'a, T, S, TRACK>, linked::raw::Index) {
        (self.lane, self.index)
    }

    pub(in crate::depot::queue::pool) const fn new(
        lane: pool::raw::Lane<'a, T, S, TRACK>,
        index: linked::raw::Index,
    ) -> Self {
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

    /// Consumes this front and retains its original lane for continued processing.
    pub fn take(self) -> (T, pool::raw::Lane<'a, T, S, TRACK>) {
        // SAFETY: Front retains this initialized front and its exact lane policy.
        let value = unsafe {
            self.index
                .pop::<_, TRACK>(&mut self.lane.slot.queue, self.lane.store)
        };
        (value, self.lane)
    }

    pub fn pop(self) -> T {
        self.take().0
    }

    /// Removes this front without reading or destroying its payload.
    pub fn forget(self) -> pool::raw::Lane<'a, T, S, TRACK> {
        // SAFETY: Front retains the unchanged head and its exact accounting policy.
        unsafe {
            self.index
                .unlink(&mut self.lane.slot.queue, self.lane.store)
        };
        // SAFETY: the payload is deliberately forgotten; the slot retains its exact refund.
        drop(unsafe {
            linked::raw::Vacant::detached(
                linked::raw::Borrow::<_, TRACK>(self.lane.store),
                self.index,
            )
        });
        self.lane
    }
}

impl<'a, T, S> Front<'a, T, S> {
    /// Retains this exact slot while its front owner is transformed or returned.
    pub fn remove(self) -> Lease<linked::raw::Vacant<T, linked::raw::Bound<'a, T>>, lease::Open> {
        let lane = self.lane;
        // SAFETY: Front owns this initialized slot and its exact counted store and lane.
        let owner = unsafe { linked::raw::Bound::new(&mut lane.slot.queue, lane.store) };
        let (value, claim) = unsafe { owner.detach(self.index) }.take();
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
        mem::size_of::<(u64, pool::raw::Lane<'static, u64>)>()
            == mem::size_of::<Front<'static, u64, ()>>()
    );
};
