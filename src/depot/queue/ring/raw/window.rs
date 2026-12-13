use std::{mem, num::NonZero};

use crate::depot::{
    capacity::{Count, Reason},
    queue::ring,
};

pub struct Window<T> {
    pub(super) storage: ring::Storage<T, Count>,
    pub(super) state: ring::raw::State<u32>,
}

impl<T> Window<T> {
    pub const fn new(limit: Count) -> Self {
        Self {
            storage: ring::Storage::empty(limit),
            state: ring::raw::State::EMPTY,
        }
    }

    pub const fn limit(&self) -> usize {
        self.storage.state().get()
    }

    pub const fn capacity(&self) -> usize {
        self.storage.extent().get()
    }

    pub fn len(&self) -> usize {
        self.state.len()
    }

    pub fn is_empty(&self) -> bool {
        self.state.is_empty()
    }

    pub fn try_grow(&mut self, floor: NonZero<u32>) -> Result<ring::raw::Growth<'_, T>, Reason> {
        let capacity = self.capacity();
        let spare = if self.len() == capacity {
            let required = capacity.checked_add(1).ok_or(Reason::Full)?;
            let target =
                Count::geometric(capacity, required, self.limit(), floor).ok_or(Reason::Full)?;
            Some(ring::Storage::try_new(Count::new(target.get()), ()).map_err(Reason::Allocation)?)
        } else {
            None
        };
        Ok(ring::raw::Growth { ring: self, spare })
    }

    pub(in crate::depot) unsafe fn vacant(&mut self) -> ring::raw::Tail<'_, T> {
        ring::raw::Tail(self)
    }

    pub fn as_slices(&self) -> (&[T], &[T]) {
        ring::raw::slices(&self.storage, self.state)
    }

    pub fn edge<const LAST: bool>(&self) -> Option<&T> {
        ring::raw::edge::<LAST, _>(&self.storage, self.state)
    }

    pub fn scan<const REVERSE: bool>(&mut self) -> ring::raw::Sweep<'_, T, REVERSE> {
        ring::raw::Sweep {
            original: mem::replace(&mut self.state, ring::raw::State::EMPTY),
            ring: self,
            step: 0,
            edge: 0,
            holes: 0,
        }
    }
}

impl<T> Drop for Window<T> {
    fn drop(&mut self) {
        ring::raw::retire(&mut self.storage, self.state);
    }
}
