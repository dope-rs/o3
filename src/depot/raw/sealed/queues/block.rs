use std::{mem, ptr, slice};

use crate::{
    alloc,
    depot::{
        arena::linked::{self, fifo},
        capacity,
        queue::pool,
    },
};

/// Owns the linked-slot region and every initialized lane in its allocation.
pub(in crate::depot) struct QueueBlock<
    T,
    Q,
    C: crate::depot::raw::Count = capacity::Count,
    const TAIL_FIRST: bool = false,
> {
    store: linked::raw::Store<T>,
    slots: ptr::NonNull<Q>,
    lanes: C,
}

pub(in crate::depot) struct QueueSlot<S> {
    pub(in crate::depot) queue: fifo::Fifo,
    pub(in crate::depot) state: S,
}

impl<S> QueueSlot<S> {
    pub(in crate::depot) const fn new(state: S) -> Self {
        Self {
            queue: fifo::Fifo::new(),
            state,
        }
    }
}

impl<T, Q, C: crate::depot::raw::Count, const TAIL_FIRST: bool> QueueBlock<T, Q, C, TAIL_FIRST> {
    pub(in crate::depot) fn try_new(count: capacity::Count, lanes: C) -> Result<Self, alloc::Error>
    where
        Q: pool::Init<C>,
    {
        let capacity = linked::raw::Capacity::new(count.get())?;
        let counted = lanes.count();
        let len = counted.get();
        let bundle = capacity.bundle().try_tail::<Q>(len)?;
        let fields = bundle.try_allocate()?;
        let slots = fields.tail();
        let tail: &mut [mem::MaybeUninit<Q>] =
            unsafe { slice::from_raw_parts_mut(slots.as_ptr().cast(), len) };
        for (index, slot) in (0..counted.raw()).zip(tail) {
            slot.write(Q::init(capacity::Count::new(index)));
        }
        Ok(Self {
            // SAFETY: the bundle's first region has this exact slot capacity.
            store: unsafe { linked::raw::Store::bind(capacity, fields.prior().root()) },
            slots,
            lanes,
        })
    }

    pub(in crate::depot) const fn count(&self) -> C {
        self.lanes
    }

    pub(in crate::depot) const fn store(&self) -> &linked::raw::Store<T> {
        &self.store
    }

    pub(in crate::depot) fn slots(&self) -> &[Q] {
        // SAFETY: this owner initializes every lane before publication and retains its extent.
        unsafe { slice::from_raw_parts(self.slots.as_ptr(), self.lanes.count().get()) }
    }
}

impl<T, S> QueueBlock<T, QueueSlot<S>> {
    pub(in crate::depot) fn split(&mut self) -> (&linked::raw::Store<T>, &mut [QueueSlot<S>]) {
        // SAFETY: the exact initialized tail is disjoint from the store.
        let slots = unsafe { slice::from_raw_parts_mut(self.slots.as_ptr(), self.lanes.get()) };
        (&self.store, slots)
    }
}

impl<T, Q, C: crate::depot::raw::Count, const TAIL_FIRST: bool> Drop
    for QueueBlock<T, Q, C, TAIL_FIRST>
{
    fn drop(&mut self) {
        // SAFETY: terminal ownership excludes every loan into either initialized region.
        if !TAIL_FIRST {
            unsafe { self.store.drop_values() };
        }
        let len = self.lanes.count().get();
        let slots = ptr::slice_from_raw_parts_mut(self.slots.as_ptr(), len);
        unsafe { ptr::drop_in_place(slots) };
        if TAIL_FIRST {
            unsafe { self.store.drop_values() };
        }
        let bundle = self.store.capacity().bundle();
        // SAFETY: the immutable count reconstructs the allocation's original tail.
        let bundle = unsafe { bundle.tail::<Q>(len) };
        unsafe { bundle.deallocate(self.store.pointer().cast()) };
    }
}
