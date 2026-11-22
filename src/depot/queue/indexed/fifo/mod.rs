use std::{marker, mem, num::NonZero};

pub use entry::Entry;
pub(in crate::depot::queue::indexed) use nodes::{NodeEntry, Store};

use crate::depot::{
    capacity,
    queue::{indexed::fifo, links},
};

mod entry;
mod nodes;
pub mod staged;

/// A fixed-capacity FIFO whose physical index is supplied by the caller.
pub struct List<T = (), I: crate::depot::raw::Compact = u32> {
    pub(in crate::depot::queue::indexed) store: fifo::Store<T>,
    index: marker::PhantomData<fn() -> I>,
}

#[derive(Clone, Copy)]
struct Counted<I>(capacity::Count, marker::PhantomData<fn(I) -> I>);

impl<I: crate::depot::raw::Compact> Counted<I> {
    fn try_new(capacity: usize) -> Result<Self, crate::alloc::Error> {
        let count =
            capacity::Count::try_index(capacity, I::MAX as usize, crate::alloc::Error::Overflow)?;
        Ok(Self(count, marker::PhantomData))
    }
}

// SAFETY: the private constructor admits only positions representable by I.
unsafe impl<I: crate::depot::raw::Compact> crate::depot::raw::Count<I> for Counted<I> {
    fn count(self) -> capacity::Count {
        self.0
    }
}

impl<T> List<T> {
    /// Allocates a nonempty domain and queues its first physical slot.
    pub fn try_with(count: NonZero<u32>, first: T) -> Result<Self, crate::alloc::Error> {
        let queue = Self::try_count(count)?;
        let index = links::Index::from(NonZero::<u32>::MIN);
        // SAFETY: the retained nonzero count admits this initialized vacant slot.
        let entry = unsafe { queue.store.at(index.get()) };
        Slot::<_, fifo::Vacant> {
            entry,
            phase: marker::PhantomData,
        }
        .push_back(first);
        Ok(queue)
    }
}

impl<T, I: crate::depot::raw::Compact> List<T, I> {
    pub fn try_new(capacity: usize) -> Result<Self, crate::alloc::Error> {
        Self::try_count(Counted::try_new(capacity)?)
    }

    pub fn try_count<C: crate::depot::raw::Count<I>>(
        count: C,
    ) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            store: fifo::Store::try_count(count.count(), || ())?,
            index: marker::PhantomData,
        })
    }

    pub fn pop_front(&mut self) -> Option<T> {
        Some(self.pop_head()?.1)
    }

    pub(in crate::depot::queue::indexed) fn pop_head(&mut self) -> Option<(links::Index, T)> {
        let index = self.store.chain::<0>().first()?;
        // SAFETY: this exclusive loan retains the original initialized head.
        Some((index, unsafe {
            self.store.at(index.get()).take_head::<0>(index)
        }))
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

    pub fn entry(&mut self, index: I) -> Option<Entry<'_, T, I>> {
        let raw = index.into_raw();
        let entry = self.store.get(raw as usize)?;
        // SAFETY: the retained physical slot is below the compact sentinel.
        Some(
            if !entry.linked::<0>(unsafe { links::Index::new_raw(raw) }) {
                Entry::Vacant(Slot {
                    entry,
                    phase: marker::PhantomData,
                })
            } else {
                Entry::Occupied(Slot {
                    entry,
                    phase: marker::PhantomData,
                })
            },
        )
    }

    pub fn vacant_entry(&mut self, index: I) -> Option<fifo::Slot<'_, T, fifo::Vacant, I>> {
        match self.entry(index)? {
            Entry::Vacant(entry) => Some(entry),
            Entry::Occupied(_) => None,
        }
    }
}

const _: () = {
    assert!(mem::size_of::<List<u64>>() == 3 * mem::size_of::<usize>());
    assert!(
        mem::size_of::<fifo::Slot<'static, u64, fifo::Vacant>>() == 2 * mem::size_of::<usize>()
    );
    assert!(
        mem::size_of::<fifo::Slot<'static, u64, fifo::Occupied>>() == 2 * mem::size_of::<usize>()
    );
};

/// One exclusive FIFO position with its occupied or vacant phase retained.
#[must_use]
pub struct Slot<'a, T, P, I: crate::depot::raw::Compact = u32> {
    entry: NodeEntry<'a, T>,
    phase: Domain<'a, T, P, I>,
}

impl<'a, T, I: crate::depot::raw::Compact> Slot<'a, T, fifo::Vacant, I> {
    pub fn push_back(self, value: T) {
        // SAFETY: this exclusive capability retains the vacant slot and its exact owner.
        unsafe {
            self.entry
                .write_back::<0, false>(self.entry.position(), value)
        };
    }
}

impl<'a, T, I: crate::depot::raw::Compact> Slot<'a, T, fifo::Occupied, I> {
    pub fn get(&self) -> &T {
        unsafe { (*self.entry.value::<0>()).assume_init_ref() }
    }

    pub fn remove(self) -> (Slot<'a, T, fifo::Vacant, I>, T) {
        unsafe { self.entry.unlink::<0>(self.entry.position()) };
        let value = unsafe { (*self.entry.value::<0>()).assume_init_read() };
        (
            Slot {
                entry: self.entry,
                phase: marker::PhantomData,
            },
            value,
        )
    }

    pub fn clear(self) {
        unsafe { self.entry.unlink::<0>(self.entry.position()) };
        unsafe { (*self.entry.value::<0>()).assume_init_drop() };
    }
}

pub enum Vacant {}
pub enum Occupied {}

type Domain<'a, T, P, I> = marker::PhantomData<(&'a mut T, fn(P, I) -> (P, I))>;
