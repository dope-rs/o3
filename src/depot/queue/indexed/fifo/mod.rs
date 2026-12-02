use std::{marker, mem, num::NonZero};

pub use entry::Entry;

use crate::depot::{
    capacity,
    index::Initialized,
    queue::{
        self,
        indexed::{exact, fifo},
        links,
    },
};

mod entry;
pub mod store;

/// A fixed-capacity FIFO whose physical index is supplied by the caller.
pub struct List<T = (), I: crate::depot::raw::Compact = u32> {
    pub(in crate::depot::queue) store: store::Store<T>,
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
            store: store::Store::try_count(count.count(), |_| ())?,
            index: marker::PhantomData,
        })
    }

    pub fn pop_front(&mut self) -> Option<T> {
        Some(self.pop_head()?.1)
    }

    pub(in crate::depot::queue::indexed) fn pop_head(&mut self) -> Option<(links::Index, T)> {
        let index = self.store.queue::<0>().chain().first()?;
        // SAFETY: this exclusive loan retains the original initialized head.
        Some((index, unsafe {
            self.store.at(index.get()).take_head::<0>(index)
        }))
    }

    pub fn len(&self) -> usize {
        self.store.queue::<0>().chain().len()
    }

    pub fn capacity(&self) -> usize {
        self.store.capacity()
    }

    pub fn is_empty(&self) -> bool {
        self.store.queue::<0>().chain().is_empty()
    }

    pub fn entry(&mut self, index: I) -> Option<Entry<'_, T, I>> {
        let raw = index.into_raw();
        let entry = self.store.get(raw as usize)?;
        // SAFETY: the retained physical slot is below the compact sentinel.
        Some(
            if !entry.is_linked::<0>(unsafe { links::Index::new_raw(raw) }) {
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
    assert!(mem::size_of::<fifo::Slot<'_, u64, fifo::Vacant>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<fifo::Slot<'_, u64, fifo::Occupied>>() == 2 * mem::size_of::<usize>());
};

/// One exclusive FIFO position with its occupied or vacant phase retained.
#[must_use]
pub struct Slot<'a, T, P, I: crate::depot::raw::Compact = u32> {
    entry: store::Entry<'a, T>,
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
        unsafe { self.entry.unlink::<0, false>(self.entry.position()) };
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
        unsafe { self.entry.unlink::<0, false>(self.entry.position()) };
        unsafe { (*self.entry.value::<0>()).assume_init_drop() };
    }
}

pub enum Vacant {}
pub enum Occupied {}

type Domain<'a, T, P, I> = marker::PhantomData<(&'a mut T, fn(P, I) -> (P, I))>;

impl<T: Copy + Eq, I: crate::depot::raw::Compact> fifo::List<T, I> {
    pub fn sweep(&mut self, limit: usize) -> queue::Sweep<'_, Self> {
        let left = limit.min(self.len());
        queue::Sweep {
            owner: self,
            remaining: left,
        }
    }

    pub fn try_entry(&mut self, index: I) -> Result<exact::Entry<'_, T, I>, exact::Bounds<I>> {
        let capacity = self.store.capacity();
        if index.into_raw() as usize >= capacity {
            return Err(exact::Bounds { index, capacity });
        }
        Ok(exact::Entry { owner: self, index })
    }

    pub fn front(&self) -> Option<T> {
        self.store.queue::<0>().front()
    }

    /// Removes the head while retaining its original physical-slot admission.
    pub fn pop(
        &mut self,
    ) -> Option<(crate::depot::raw::Proof<(&mut Self, I), Initialized<()>>, T)> {
        let (index, value) = self.pop_head()?;
        // SAFETY: the retained owner still contains the exact initialized physical node.
        Some((
            unsafe { crate::depot::raw::Proof::new((self, I::from_raw(index.raw()))) },
            value,
        ))
    }
}
