use crate::{alloc, alloc::array};
use std::{cell, marker, mem, num};

pub use cursor::{Cursor, fill::Fill, limit::Limit};
use layout::NonEmpty;
pub(in crate::buffer) use layout::Tally;
pub use layout::{Layout, fixed::Fixed, width::Width};
pub use span::{Span, append::Append};

use crate::{
    buffer,
    buffer::{
        resident::{self, staging},
        write::consume,
    },
};

pub mod borrowed;
mod layout;
pub mod owners;
pub(in crate::buffer) mod raw;
pub mod state;

#[repr(transparent)]
pub struct Pool<S: state::State = state::Uninit, K: crate::buffer::raw::Backing = owners::Plain> {
    core: owners::raw::Ptr<K, S>,
}

impl<S: state::State> Pool<S, owners::Plain<Layout>> {
    pub fn try_new(slots: usize, cap: usize) -> Result<Self, CreateError> {
        let layout = Layout::new(slots, cap).map_err(CreateError::Layout)?;
        Self::try_from(layout).map_err(CreateError::Exhausted)
    }
}

impl<L: Into<Layout>, S: state::State> Pool<S, owners::Plain<L>>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub fn try_from(layout: L) -> Result<Self, crate::alloc::Exhausted> {
        Ok(Self {
            core: owners::raw::Block::<owners::Plain<_>, S>::try_new(layout)?,
        })
    }
}

impl<S: state::State, const CAPACITY: usize> Pool<S, owners::Plain<Width<CAPACITY>>> {
    /// Copies fixed-width source arrays into one newly acquired complete slot.
    pub fn copy<const PARTS: usize, const WIDTH: usize>(
        &self,
        sources: [&[u8; WIDTH]; PARTS],
    ) -> Option<Span<owners::Plain<Width<CAPACITY>>, Owned, S>> {
        const { assert!(PARTS * WIDTH == CAPACITY, "width") }
        let span = self.acquire()?;
        Some(raw::copy_in(
            span,
            sources.map(|source| source.as_slice()),
            CAPACITY,
        ))
    }
}

impl<S: state::State, K: crate::buffer::raw::Backing> Pool<S, K> {
    pub fn acquire(&self) -> Option<Span<K, Owned, S>> {
        self.core.acquire()
    }

    /// Acquires a slot whose lifetime is tied to this pool borrow.
    /// Like [`acquire`](Self::acquire), the active slot keeps its allocation alive.
    pub fn borrow(&self) -> Option<Span<K, Borrowed<'_>, S>> {
        Some(
            self.core
                .acquire()?
                .with_root(Borrowed(marker::PhantomData)),
        )
    }

    pub fn capacity(&self) -> num::NonZero<u32> {
        self.core.capacity()
    }

    pub fn slots(&self) -> usize {
        self.core.slots()
    }

    pub fn available(&self) -> usize {
        self.core.available()
    }
}

impl<L> Pool<state::Uninit, owners::Plain<L>>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    /// Copies one complete slice into a newly acquired slot.
    pub fn try_copy(
        &self,
        bytes: &[u8],
    ) -> Result<Option<Span<owners::Plain<L>, Owned, Frozen>>, consume::Error> {
        consume::Error::check(bytes.len(), self.capacity().get() as usize)?;
        let Some(span) = self.acquire() else {
            return Ok(None);
        };
        Ok(Some(raw::copy_in(span, bytes, bytes.len()).freeze()))
    }

    #[must_use]
    pub fn cursor(&self) -> Option<Cursor<L>> {
        self.acquire().map(Cursor::from)
    }

    #[must_use]
    pub fn view(&self) -> Option<Cursor<L, Borrowed<'_>>> {
        self.borrow().map(Cursor::from)
    }
}

impl<S: state::State, K: crate::buffer::raw::Backing> Drop for Pool<S, K> {
    fn drop(&mut self) {
        self.core.release_root();
    }
}

impl<'d> Pool<state::Uninit, owners::Resident<'d>> {
    pub(in crate::buffer) fn try_account(
        tally: Tally,
        budget: resident::Budget<'d>,
    ) -> Result<Self, resident::AllocError> {
        let core =
            owners::raw::Block::<owners::Resident<'_>, state::Uninit>::try_new(tally, budget)?;
        Ok(Self { core })
    }

    pub(in crate::buffer) fn staged<I: buffer::raw::Transfer>(
        reserve: staging::Reserve<&Self, &owners::Measured<I>>,
    ) -> Option<Span<owners::Resident<'d>>> {
        let (pool, _, src) = reserve.into_parts();
        Some(raw::copy_in(pool.acquire()?, src.input(), src.len()))
    }
}

const _: () =
    assert!(size_of::<Pool<state::Uninit, owners::Resident<'static>>>() == size_of::<usize>());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Capacity(consume::Error),
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrowingError {
    Warm {
        requested: num::NonZero<u32>,
        maximum: u32,
    },
    Exhausted(crate::alloc::Exhausted),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateError {
    Layout(LayoutError),
    Exhausted(crate::alloc::Exhausted),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    ZeroCapacity,
    SlotsTooLarge,
    CapacityTooLarge,
    PlainDataArray {
        slots: u32,
        capacity: u32,
    },
    PlainData {
        slots: u32,
        capacity: u32,
    },
    AccountedData {
        slots: u32,
        capacity: u32,
        tally: u32,
    },
}

const _: () = {
    assert!(size_of::<Pool>() == size_of::<usize>());
    assert!(size_of::<Pool<state::Uninit, owners::Plain<Fixed<1, 1>>>>() == size_of::<usize>());
    assert!(size_of::<Pool<state::Uninit, owners::Plain<Width<1>>>>() == size_of::<usize>());
    assert!(size_of::<LayoutError>() == 16);
};

/// One slot edge that independently retains its pool allocation.
#[derive(Clone, Copy, Debug)]
pub struct Owned;

/// A slot whose writable state has been consumed.
#[derive(Debug)]
pub struct Frozen;

/// One slot edge whose allocation remains live through an exact pool borrow.
#[derive(Clone, Copy, Debug)]
pub struct Borrowed<'pool>(pub(in crate::buffer::pool) marker::PhantomData<&'pool ()>);

mod cursor;

mod span;

/// A pool that allocates bounded geometric groups on demand.
/// Groups stay at stable addresses, preserving both owned and borrowed slots
/// across later growth.
pub struct Growing {
    groups: array::raw::Block<cell::Cell<mem::MaybeUninit<Pool>>, usize>,
    plan: Layout,
    allocated: cell::Cell<u32>,
    initialized: cell::Cell<u8>,
    hint: cell::Cell<u8>,
}

impl Growing {
    /// Creates the first slot group eagerly and reserves every group pointer.
    pub fn try_new(plan: Layout) -> Result<Self, alloc::Exhausted> {
        raw::try_groups(plan, plan.next(0))
    }

    /// Allocates exactly `warm` initial slots without reducing the growth bound.
    /// Rejects a warm group larger than the plan before allocating anything.
    pub fn try_warm(plan: Layout, warm: num::NonZero<u32>) -> Result<Self, GrowingError> {
        let first = plan.try_prefix(warm)?;
        raw::try_groups(plan, Some(first)).map_err(GrowingError::Exhausted)
    }

    /// Returns unclaimed slots, including groups not yet allocated.
    /// Allocating those groups may still exhaust memory.
    pub fn available(&self) -> usize {
        let vacant = self.plan.slots() - self.allocated.get();
        vacant as usize + raw::groups(self).iter().map(Pool::available).sum::<usize>()
    }

    /// Returns whether every configured slot is already claimed.
    pub fn is_full(&self) -> bool {
        self.plan.slots() == self.allocated.get()
            && raw::groups(self).iter().all(|pool| pool.available() == 0)
    }

    /// Acquires a slot tied to this pool borrow, retaining it through growth.
    pub fn try_borrow(
        &self,
    ) -> Result<Option<Span<owners::Plain, Borrowed<'_>>>, alloc::Exhausted> {
        Ok(self
            .try_acquire()?
            .map(|span| span.with_root(Borrowed(marker::PhantomData))))
    }

    /// Acquires an owned lease, growing only after every published group is full.
    pub fn try_acquire(&self) -> Result<Option<Span>, alloc::Exhausted> {
        raw::acquire_group(self)
    }

    fn count(plan: Layout, first: Option<NonEmpty>) -> u8 {
        first.map_or(0, |first| {
            let warm = first.into_layout().slots();
            let shift = (plan.slots().bit_width() - warm.bit_width()) & 31;
            (1 + shift + u32::from((warm << shift) < plan.slots())) as u8
        })
    }
}

const _: () = {
    assert!(mem::size_of::<Growing>() == 4 * mem::size_of::<usize>());
    assert!(mem::size_of::<Result<Growing, alloc::Exhausted>>() == mem::size_of::<Growing>());
};

impl Drop for Growing {
    fn drop(&mut self) {
        raw::clear_groups(self);
    }
}
