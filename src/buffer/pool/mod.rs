use std::{marker, num};

use layout::NonEmpty;
pub(in crate::buffer) use layout::Tally;
pub use layout::{Layout, fixed::Fixed, width::Width};
pub use sealed::cursor::{Cursor, fill::Fill, limit::Limit};
pub use sealed::growing::Growing;
pub use sealed::repair::{Repair, RepairError};
pub use sealed::span::{
    Span,
    append::{Append, Field},
};

use crate::buffer::{resident, write::consume};

pub mod borrowed;
mod layout;
pub mod owners;
pub mod packed;
pub mod pattern;
mod sealed;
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

pub struct Fragments<'a, const PARTS: usize, const WIDTH: usize, const CAPACITY: usize> {
    parts: [&'a [u8; WIDTH]; PARTS],
}

impl<'a, const PARTS: usize, const WIDTH: usize, const CAPACITY: usize>
    Fragments<'a, PARTS, WIDTH, CAPACITY>
{
    pub const fn new(parts: [&'a [u8; WIDTH]; PARTS]) -> Self {
        const { assert!(matches!(PARTS.checked_mul(WIDTH), Some(bytes) if bytes == CAPACITY)) }
        Self { parts }
    }
}

impl<S: state::State, const CAPACITY: usize> Pool<S, owners::Plain<Width<CAPACITY>>> {
    pub fn copy<const PARTS: usize, const WIDTH: usize>(
        &self,
        parts: Fragments<'_, PARTS, WIDTH, CAPACITY>,
    ) -> Option<Span<owners::Plain<Width<CAPACITY>>, Owned, S>> {
        Some(sealed::copy_in(self.acquire()?, &parts.parts))
    }
}

impl<S: state::State, K: crate::buffer::raw::Backing> Pool<S, K> {
    pub fn acquire(&self) -> Option<Span<K, Owned, S>> {
        owners::raw::Ptr::acquire(self, Owned)
    }

    /// Acquires a slot whose lifetime is tied to this pool borrow.
    /// Like [`acquire`](Self::acquire), the active slot keeps its allocation alive.
    pub fn borrow(&self) -> Option<Span<K, Borrowed<'_>, S>> {
        owners::raw::Ptr::acquire(self, Borrowed(marker::PhantomData))
    }

    pub fn capacity(&self) -> num::NonZero<u32> {
        self.core.shape().capacity()
    }

    pub fn slots(&self) -> usize {
        self.core.shape().slots() as usize
    }

    pub fn available(&self) -> usize {
        self.core.available()
    }
}

impl<L> Pool<state::Uninit, owners::Plain<L>>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub fn try_copy_mut(
        &self,
        bytes: &[u8],
    ) -> Result<Option<Span<owners::Plain<L>>>, consume::Error> {
        consume::Error::check(bytes.len(), self.capacity().get() as usize)?;
        let Some(span) = self.acquire() else {
            return Ok(None);
        };
        Ok(Some(sealed::copy_in(span, bytes)))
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

impl<'d> Pool<state::Uninit, owners::Resident<'d>> {
    pub(in crate::buffer) fn try_account(
        tally: Tally,
        budget: resident::Budget<'d>,
    ) -> Result<Self, resident::AllocError> {
        let core =
            owners::raw::Block::<owners::Resident<'_>, state::Uninit>::try_new(tally, budget)?;
        Ok(Self { core })
    }

    pub(in crate::buffer) fn staged<I: owners::Known>(
        &self,
        src: &I,
    ) -> Option<Span<owners::Resident<'d>>> {
        Some(sealed::copy_in(self.acquire()?, src))
    }
}

const _: () =
    assert!(size_of::<Pool<state::Uninit, owners::Resident<'static>>>() == size_of::<usize>());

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
    SlotsTooWide,
    CapTooWide,
    PlainArray {
        slots: u32,
        capacity: u32,
    },
    PlainData {
        slots: u32,
        capacity: u32,
    },
    ChargedData {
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
