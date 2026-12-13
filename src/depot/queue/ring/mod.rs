//! Exact-capacity local ring queues.

use std::{iter, mem, num::NonZero, slice};

pub use full::Full;
pub use pool::Pool;

use crate::{
    alloc::{self, array},
    depot::capacity,
};

mod full;
mod pool;
pub mod raw;

type Storage<T, S = ()> = array::raw::Block<mem::MaybeUninit<T>, capacity::Count, S>;

#[must_use = "publish the reserved value or drop the permit"]
pub struct Permit<'a, T> {
    pool: &'a Pool<T>,
}

impl<T> Permit<'_, T> {
    pub fn push_back(self, value: T) {
        raw::publish(self, value);
    }
}

impl<T> Drop for Permit<'_, T> {
    fn drop(&mut self) {
        let free = self.pool.storage.state();
        free.set(free.get() + 1);
    }
}

const _: () = {
    assert!(size_of::<Permit<'_, u64>>() == size_of::<usize>());
    assert!(size_of::<Option<Permit<'_, u64>>>() == size_of::<Permit<'_, u64>>());
};

/// An exclusive FIFO with one exact, fixed backing allocation.
pub struct Fifo<T> {
    storage: Storage<T>,
    state: raw::State<u32>,
}

impl<T> Fifo<T> {
    pub fn try_new(capacity: capacity::Count) -> Result<Self, alloc::Error> {
        Ok(Self {
            storage: Storage::try_new(capacity, ())?,
            state: raw::State::EMPTY,
        })
    }

    pub fn try_with(capacity: NonZero<u32>, first: Option<T>) -> Result<Self, alloc::Error> {
        let mut queue = Self::try_new(capacity::Count::new(capacity.get()))?;
        if let Some(first) = first {
            raw::Vacant(&mut queue).push_back(first);
        }
        Ok(queue)
    }

    pub fn vacant(&mut self) -> Option<raw::Vacant<'_, T>> {
        self.try_vacant().ok()
    }

    pub fn try_vacant(&mut self) -> Result<raw::Vacant<'_, T>, Full> {
        let capacity = *self.storage.extent();
        if self.len() == capacity.get() {
            return Err(Full { capacity });
        }
        Ok(raw::Vacant(self))
    }

    pub fn pop_front(&mut self) -> Option<T> {
        Some(self.front_entry()?.remove())
    }

    pub fn front_entry(&mut self) -> Option<raw::Front<'_, T>> {
        if self.is_empty() {
            return None;
        }
        Some(raw::Front(self))
    }

    pub fn clear(&mut self) {
        if !self.is_empty() {
            let state = mem::replace(&mut self.state, raw::State::EMPTY);
            raw::retire(&mut self.storage, state);
        }
    }

    pub const fn capacity(&self) -> usize {
        self.storage.extent().get()
    }

    pub fn len(&self) -> usize {
        self.state.len()
    }

    pub fn count(&self) -> capacity::Count {
        self.state.count()
    }

    pub fn is_empty(&self) -> bool {
        self.state.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.len() == self.capacity()
    }

    pub fn front(&self) -> Option<&T> {
        raw::edge::<false, _>(&self.storage, self.state)
    }

    pub fn as_slices(&self) -> (&[T], &[T]) {
        raw::slices(&self.storage, self.state)
    }
}

impl<'a, T> IntoIterator for &'a Fifo<T> {
    type Item = &'a T;
    type IntoIter = iter::Chain<slice::Iter<'a, T>, slice::Iter<'a, T>>;

    fn into_iter(self) -> Self::IntoIter {
        let (front, back) = self.as_slices();
        front.iter().chain(back)
    }
}

impl<'a, T> IntoIterator for &'a mut Fifo<T> {
    type Item = &'a mut T;
    type IntoIter = iter::Chain<slice::IterMut<'a, T>, slice::IterMut<'a, T>>;

    fn into_iter(self) -> Self::IntoIter {
        let (front, back) = raw::slices_mut(self);
        front.iter_mut().chain(back)
    }
}

impl<T> Drop for Fifo<T> {
    fn drop(&mut self) {
        raw::retire(&mut self.storage, self.state);
    }
}

const _: () = {
    assert!(size_of::<Fifo<u64>>() == 3 * size_of::<usize>());
    assert!(size_of::<raw::Front<'static, u64>>() == size_of::<usize>());
    assert!(size_of::<Option<raw::Front<'static, u64>>>() == size_of::<usize>());
    assert!(size_of::<raw::Vacant<'static, u64>>() == size_of::<usize>());
};
