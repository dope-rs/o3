use crate::base::num::bounded;
use crate::depot::{
    capacity,
    map::priority,
    queue::{
        indexed::{exact, fifo},
        links,
    },
};

unsafe impl<'a, T: Copy + Eq, I: crate::depot::raw::Compact> crate::depot::raw::Project<I>
    for &'a mut fifo::List<T, I>
{
    type Output = exact::Entry<'a, T, I>;

    unsafe fn project(self, index: I) -> Self::Output {
        exact::Entry::from_source(unsafe { crate::depot::raw::Proof::new(((self, ()), index)) }).0
    }
}

// SAFETY: the original owner and initialized physical node remain live until projection.
// This proof cannot survive removal or transfer to another map.
unsafe impl<'a, K, P: Ord, V, H> crate::depot::raw::Project<links::Index>
    for &'a mut priority::Min<K, P, V, H>
{
    type Output = priority::Occupied<'a, K, P, V>;

    unsafe fn project(self, index: links::Index) -> Self::Output {
        // SAFETY: Project supplies this exact owner's live node for the entire output loan.
        priority::Min::entry_at(unsafe { crate::depot::raw::Proof::new((self, index)) })
    }
}

// SAFETY: Index represents every u32 below its sentinel with an exact scalar round trip.
unsafe impl crate::depot::raw::Compact for links::Index {
    const MAX: u32 = u32::MAX - 1;

    fn into_raw(self) -> u32 {
        self.raw()
    }

    unsafe fn from_raw(raw: u32) -> Self {
        // SAFETY: Compact bounds raw below the absent sentinel.
        unsafe { Self::new_raw(raw) }
    }
}

// SAFETY: a u32 count's largest represented index is below the absent sentinel.
unsafe impl crate::depot::raw::Count<links::Index> for capacity::Count {
    fn count(self) -> capacity::Count {
        self
    }
}

// SAFETY: every scalar through MAX is exactly one admitted index and round-trips unchanged.
unsafe impl<const MAX: u32> crate::depot::raw::Compact for bounded::raw::U32<0, MAX> {
    const MAX: u32 = MAX;

    fn into_raw(self) -> u32 {
        self.get()
    }

    unsafe fn from_raw(raw: u32) -> Self {
        // SAFETY: the Compact caller retains an index in 0..=MAX.
        unsafe { Self::from_proven(raw) }
    }
}
