use std::{marker, mem, num::NonZero};

use crate::depot::map::Entry;

use crate::depot::{
    capacity,
    queue::{
        indexed::{Live, Membership, exact, fifo, fifo::store},
        links,
    },
};

/// A fixed-capacity FIFO whose physical index is supplied by the caller.
pub struct List<T = (), I: crate::depot::raw::Compact = u32> {
    pub(in crate::depot::queue) store: store::Store<T>,
    index: marker::PhantomData<fn() -> I>,
}

impl<T> List<T> {
    /// Allocates a nonempty domain and queues its first physical slot.
    pub fn try_with(count: NonZero<u32>, first: T) -> Result<Self, crate::alloc::Error> {
        let queue = Self::try_count(count)?;
        let index = links::Index::from(NonZero::<u32>::MIN);
        // SAFETY: the retained nonzero count admits this initialized vacant slot.
        let entry = unsafe { queue.store.at(index) };
        // SAFETY: construction leaves every plane vacant before this first publication.
        unsafe { entry.write_back::<0, false>(first) };
        Ok(queue)
    }
}

impl<T, I: crate::depot::raw::Compact> List<T, I> {
    pub fn try_new(capacity: usize) -> Result<Self, crate::alloc::Error> {
        let count =
            capacity::Count::try_index(capacity, I::MAX as usize, crate::alloc::Error::Overflow)?;
        Ok(Self {
            store: store::Store::try_count(count, |_index| ())?,
            index: marker::PhantomData,
        })
    }

    pub fn try_count<C: crate::depot::raw::Count<I>>(
        count: C,
    ) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            store: store::Store::try_count(count.count(), |_index| ())?,
            index: marker::PhantomData,
        })
    }

    pub fn pop_front(&mut self) -> Option<T> {
        Some(self.pop_head()?.1)
    }

    pub(in crate::depot::queue::indexed) fn pop_head(&mut self) -> Option<(links::Index, T)> {
        let (vacant, value) =
            store::Plane::<_, _, 1, 0, true, true>::first(&mut self.store)?.remove();
        Some((vacant.0.position(), value))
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

    pub fn entry(&mut self, index: I) -> Option<Membership<'_, T, (), 1, 0>> {
        let slot = self.store.get(index.into_raw() as usize)?;
        // SAFETY: the original exclusive FIFO loan retains this plane until the result is consumed.
        Some(unsafe { slot.classify::<0>() })
    }

    pub fn vacant_entry(&mut self, index: I) -> Option<store::Plane<'_, T, (), 1, 0, false>> {
        match self.entry(index)? {
            Entry::Vacant(slot) => Some(slot),
            Entry::Occupied(_) => None,
        }
    }
}

const _: () = {
    assert!(mem::size_of::<List<u64>>() == 3 * mem::size_of::<usize>());
    assert!(
        mem::size_of::<store::Plane<'_, u64, (), 1, 0, false>>() == 2 * mem::size_of::<usize>()
    );
    assert!(mem::size_of::<store::Plane<'_, u64, (), 1, 0, true>>() == 2 * mem::size_of::<usize>());
};

impl<T: Copy + Eq, I: crate::depot::raw::Compact> List<T, I> {
    pub fn sweep(&mut self, limit: usize) -> fifo::Sweep<'_, Self> {
        let left = limit.min(self.len());
        fifo::Sweep {
            owner: self,
            remaining: left,
        }
    }

    pub fn try_entry(&mut self, index: I) -> Result<exact::Entry<'_, T, I>, exact::Bounds<I>> {
        let row = self
            .store
            .get(index.into_raw() as usize)
            .ok_or(exact::Bounds {
                index,
                capacity: self.store.capacity(),
            })?;
        let index = row.position();
        Ok(exact::Entry { owner: self, index })
    }

    pub fn front(&self) -> Option<T> {
        self.store.queue::<0>().front()
    }

    /// Removes the head while retaining its original physical-slot admission.
    pub fn pop(&mut self) -> Option<(Live<&mut Self, I>, T)> {
        let (index, value) = self.pop_head()?;
        // SAFETY: the retained owner still contains the exact initialized physical node.
        Some((
            unsafe { crate::depot::raw::Proof::new((self, I::from_raw(index.raw()))) },
            value,
        ))
    }
}
