use std::num::NonZero;

use crate::{base::num::bounded, depot::capacity};

/// A capacity within the shared hash-table index domain.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Plan {
    pub(in crate::depot::map) capacity: capacity::Count,
}

impl Plan {
    pub(in crate::depot::map) const MAX: NonZero<usize> =
        NonZero::<usize>::MIN.saturating_add((1 << 30) - 1);

    pub fn new(capacity: usize) -> Result<Self, capacity::Error> {
        if capacity > Self::MAX.get() {
            return Err(capacity::Error::new(capacity));
        }
        Ok(Self {
            capacity: capacity::Count::new(capacity as u32),
        })
    }

    pub const fn from_bounded<const MIN: u32, const MAX: u32>(
        value: bounded::raw::U32<MIN, MAX>,
    ) -> Self {
        const { assert!(MAX as usize <= Self::MAX.get()) };
        Self {
            capacity: capacity::Count::new(value.get()),
        }
    }

    #[must_use]
    pub const fn fixed<const CAPACITY: usize>() -> Self {
        const {
            assert!(
                CAPACITY <= Self::MAX.get(),
                "fixed map capacity exceeds its index domain"
            )
        }
        Self {
            capacity: capacity::Count::new(CAPACITY as u32),
        }
    }

    pub const fn capacity(self) -> capacity::Count {
        self.capacity
    }

    pub const fn counts<const N: usize, const MAX: u32>(
        lanes: [bounded::raw::U32<0, MAX>; N],
    ) -> Self {
        const { assert!(N as u128 * MAX as u128 <= Self::MAX.get() as u128) }
        let mut records = 0;
        let mut rest = lanes.as_slice();
        while let [head, tail @ ..] = rest {
            records += head.get();
            rest = tail;
        }
        Self {
            capacity: capacity::Count::new(records),
        }
    }

    pub(in crate::depot::map) const fn cells(self) -> usize {
        (self.capacity.get() * 2).next_power_of_two()
    }

    pub const fn buckets(self) -> usize {
        if self.capacity.get() == 0 {
            0
        } else {
            self.cells()
        }
    }
}

const _: () = assert!(size_of::<Plan>() == size_of::<u32>());
