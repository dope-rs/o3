//! Fixed nodes shared by borrowing FIFOs and persistent lanes.

use std::{mem, num::NonZero};

pub use sealed::{
    duplex::{Arrival, Candidate, Duplex, DuplexError, Inbox},
    front::{Front, Head},
    lane::Lane,
    lanes::Lanes,
    paired::Paired,
    view::View,
};

use crate::{
    alloc,
    depot::{self, capacity},
};

pub mod fair;

mod sealed;

pub(in crate::depot) trait Init<C> {
    fn init(index: capacity::Count) -> Self;
}

impl<S: alloc::Blank> Init<capacity::Count> for depot::raw::QueueSlot<S> {
    fn init(_: capacity::Count) -> Self {
        Self::new(S::BLANK)
    }
}

/// Validated dimensions for one persistent lane pool.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct Plan<C: crate::depot::raw::Count = capacity::Count> {
    slots: capacity::Count,
    lanes: C,
}

/// A dimension outside the lane-pool index domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Slots { requested: usize },
    Lanes { requested: usize },
}

impl Plan {
    pub fn new(slots: usize, lanes: usize) -> Result<Self, Error> {
        let slots = capacity::Count::try_from(slots).map_err(|error| Error::Slots {
            requested: error.requested(),
        })?;
        let lanes = capacity::Count::try_from(lanes).map_err(|error| Error::Lanes {
            requested: error.requested(),
        })?;
        Ok(Self::from_counts(slots, lanes))
    }

    pub const fn from_counts(slots: capacity::Count, lanes: capacity::Count) -> Self {
        Self { slots, lanes }
    }

    pub const fn slots(self) -> usize {
        self.slots.get()
    }

    pub const fn lanes(self) -> usize {
        self.lanes.get()
    }
}

impl Plan<NonZero<u32>> {
    pub const fn lane_count(self) -> NonZero<u32> {
        self.lanes
    }

    pub const fn order_limit(self) -> NonZero<u32> {
        NonZero::<u32>::MIN.saturating_add(self.shared())
    }

    const fn shared(self) -> u32 {
        self.slots.raw() - self.lanes.get()
    }

    fn try_block<T, Q: Init<NonZero<u32>>, const FIRST: bool>(
        self,
    ) -> Result<depot::raw::QueueBlock<T, Q, NonZero<u32>, FIRST>, alloc::Error> {
        let block = depot::raw::QueueBlock::try_new(self.slots, self.lanes)?;
        block.store().available.set(self.shared());
        Ok(block)
    }

    pub fn fair(capacity: usize, lanes: usize) -> Result<Self, fair::Error> {
        if capacity < lanes {
            return Err(fair::Error::TooFewSlots { capacity, lanes });
        }
        let lanes = NonZero::new(lanes).ok_or(fair::Error::ZeroLanes { capacity })?;
        let slots = capacity::Count::try_from(capacity).map_err(fair::Error::Capacity)?;
        Ok(Self {
            slots,
            lanes: capacity::Count::try_nonzero(lanes).map_err(fair::Error::Capacity)?,
        })
    }
}

const _: () = {
    assert!(mem::size_of::<Plan>() == mem::size_of::<u64>());
    assert!(mem::size_of::<Plan<NonZero<u32>>>() == 2 * mem::size_of::<u32>());
    assert!(mem::size_of::<Error>() == 2 * mem::size_of::<usize>());
};
