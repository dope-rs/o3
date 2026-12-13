use crate::base::num::bounded;
use crate::depot::{self, capacity, queue::links};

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

trait Fits<C>: depot::raw::Compact {}

impl<C> Fits<C> for u32 {}
impl Fits<capacity::Count> for links::Index {}
impl<const MIN: u32, const MAX: u32> Fits<bounded::raw::U32<MIN, MAX>>
    for bounded::raw::U32<0, MAX>
{
}

// SAFETY: a u32 count's largest represented index is below the absent sentinel.
unsafe impl<I: Fits<Self>> depot::raw::Count<I> for capacity::Count {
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

unsafe impl<const MIN: u32, const MAX: u32, I: Fits<Self>> depot::raw::Count<I>
    for bounded::raw::U32<MIN, MAX>
{
    const MIN: u32 = MIN;
    const MAX: u32 = MAX;

    fn count(self) -> capacity::Count {
        capacity::Count::new(self.get())
    }
}
