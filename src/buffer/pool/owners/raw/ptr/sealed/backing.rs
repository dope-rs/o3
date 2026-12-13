use std::num::NonZero;

use crate::buffer::{
    self,
    pool::{self, owners},
};

// SAFETY: Plain pool allocations contain no resident account table.
unsafe impl buffer::raw::Backing for owners::Plain {}

// SAFETY: Fixed admission binds both dimensions to this plain allocation.
unsafe impl<const SLOTS: usize, const CAPACITY: usize> buffer::raw::Backing
    for owners::Plain<pool::Fixed<SLOTS, CAPACITY>>
{
    const SLOTS: Option<u32> = Some(SLOTS as u32);
    const CAPACITY: Option<NonZero<u32>> = NonZero::new(CAPACITY as u32);
}

// SAFETY: Width admission binds this capacity to every plain allocation it issues.
unsafe impl<const CAPACITY: usize> buffer::raw::Backing for owners::Plain<pool::Width<CAPACITY>> {
    const CAPACITY: Option<NonZero<u32>> = NonZero::new(CAPACITY as u32);
}
// SAFETY: Resident preserves the lifetime-bound form of an accounted pool.
unsafe impl buffer::raw::Backing for owners::Resident<'_> {
    const COUNTED: bool = true;

    unsafe fn release<S>(core: owners::raw::Ptr<Self, S>) {
        // SAFETY: the terminal edge transfers the allocation and its resident debit together.
        unsafe { owners::Accounts::release(core) };
    }
}
