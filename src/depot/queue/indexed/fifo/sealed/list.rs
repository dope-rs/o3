use std::{marker, mem};

use crate::depot::{
    Bounds, capacity,
    queue::{
        indexed::{
            Live, exact,
            fifo::{self, Plane},
        },
        links,
    },
};

/// A fixed-capacity FIFO whose physical index is supplied by the caller.
pub struct List<T = (), I: crate::depot::raw::Compact = u32> {
    pub(in crate::depot::queue) store: fifo::raw::Store<T>,
    index: marker::PhantomData<fn() -> I>,
}

impl<T, I: crate::depot::raw::Compact> List<T, I> {
    pub fn try_new(capacity: usize) -> Result<Self, crate::alloc::Error> {
        let count =
            capacity::Count::try_index(capacity, I::MAX as usize, crate::alloc::Error::Overflow)?;
        Ok(Self {
            store: fifo::raw::Store::try_count(count)?,
            index: marker::PhantomData,
        })
    }

    pub fn try_count<C: crate::depot::raw::Count<I>>(
        count: C,
    ) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            store: fifo::raw::Store::try_count(count.count())?,
            index: marker::PhantomData,
        })
    }

    pub fn pop_front(&mut self) -> Option<T> {
        Some(self.pop_head()?.1)
    }

    pub(in crate::depot) fn pop_head(&mut self) -> Option<(links::Index, T)> {
        let (entry, value) = self.store.queue::<0>().next()?;
        Some((entry.position(), value))
    }

    pub fn len(&self) -> usize {
        self.store.chain::<0>().len()
    }

    pub fn capacity(&self) -> usize {
        self.store.capacity()
    }

    pub fn is_empty(&self) -> bool {
        self.store.chain::<0>().is_empty()
    }
}

const _: () = {
    assert!(mem::size_of::<List<u64>>() == 3 * mem::size_of::<usize>());
    assert!(mem::size_of::<Plane<'_, u64, (), 1, 0, false>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Plane<'_, u64, (), 1, 0, true>>() == 2 * mem::size_of::<usize>());
};

impl<T: Copy + Eq, I: crate::depot::raw::Compact> List<T, I> {
    pub fn try_entry(&mut self, index: I) -> Result<exact::Entry<'_, T, I>, Bounds<I>> {
        let row = self.store.get(index.into_raw() as usize).ok_or(Bounds {
            index,
            capacity: self.store.capacity(),
        })?;
        let index = row.position();
        Ok(exact::Entry { owner: self, index })
    }

    /// Removes the head while retaining its original physical-slot admission.
    pub fn pop(&mut self) -> Option<(Live<&mut Self, I>, T)> {
        let (index, value) = self.pop_head()?;
        // SAFETY: the retained owner still contains the exact initialized physical node.
        let live =
            unsafe { crate::depot::raw::Proof::initialized((self, I::from_raw(index.raw()))) };
        Some((live, value))
    }
}
