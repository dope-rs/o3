use std::num::NonZero;

use crate::depot::{self, arena::pool::shared, capacity, queue::indexed::planes::groups};

mod indexed;
mod owners;
mod queues;
mod slabslot;

pub(in crate::depot) use indexed::{IndexedBlock, IndexedHook, IndexedMeta, IndexedState};
pub(in crate::depot) use owners::{EndsPop, SetSource};
pub(in crate::depot) use queues::{QueueBlock, QueueSlot};
pub(in crate::depot) use slabslot::{SlabCapacity, SlabLinks, SlabSlot};

// SAFETY: every copy retains the same immutable bounded count.
unsafe impl<const MAX: usize> crate::alloc::raw::Extent for capacity::Limit<MAX> {
    fn len(&self) -> usize {
        self.get()
    }
}

// SAFETY: every copy retains the same nonzero u32 count.
unsafe impl depot::raw::Count for NonZero<u32> {
    const MIN: u32 = 1;

    fn count(self) -> capacity::Count {
        capacity::Count::new(self.get())
    }
}

// SAFETY: construction retains a nonzero count bounded by MAX and the u32 domain.
unsafe impl<const MAX: usize> depot::raw::Count for capacity::Limit<MAX> {
    const MIN: u32 = 1;
    const MAX: u32 = capacity::Limit::<MAX>::MAX as u32;

    fn count(self) -> capacity::Count {
        capacity::Count::new(capacity::Limit::count(self).get())
    }
}

// SAFETY: construction retains the immutable root count and admits its exact product.
unsafe impl<C: depot::raw::Count, const N: usize> depot::raw::Count for groups::Rows<C, N> {
    const MAX: u32 = {
        assert!(N != 0 && N <= u32::MAX as usize);
        assert!(C::MAX as u64 * N as u64 <= u32::MAX as u64);
        (C::MAX as u64 * N as u64) as u32
    };
    const MIN: u32 = {
        let _ = Self::MAX;
        (C::MIN as u64 * N as u64) as u32
    };

    fn count(self) -> capacity::Count {
        capacity::Count::new((self.root().count().raw() as u64 * N as u64) as u32)
    }
}

// SAFETY: construction retains a nonzero power of two within this immutable static bound.
unsafe impl<C: depot::raw::Count, const MULTIPLIER: usize> depot::raw::Count
    for groups::Buckets<C, MULTIPLIER>
{
    const MAX: u32 = {
        assert!(MULTIPLIER != 0 && MULTIPLIER <= u32::MAX as usize);
        let count = (C::MAX as u64 * MULTIPLIER as u64).next_power_of_two();
        assert!(count <= u32::MAX as u64);
        count as u32
    };
    const MIN: u32 = 1;

    fn count(self) -> capacity::Count {
        capacity::Count::new(self.get().get())
    }
}

// SAFETY: every resident slot owns exactly this reference domain while active.
unsafe impl<T> crate::mem::raw::Edge for shared::Resident<T> {
    fn count(&self) -> &crate::mem::raw::Count {
        &self.references
    }
}
