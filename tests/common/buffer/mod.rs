use std::{cell::Cell, collections::TryReserveError, mem::MaybeUninit, num::NonZero, ops};

use o3::alloc;
use o3::buffer::{
    self,
    bytes::scope,
    hold::{self, limits::Bound, ranges},
    resident::{
        self,
        staging::{self, reserve},
    },
    segments::assembly,
    storage::{self, text::cut},
    write::{
        Sink as _,
        consume::{self, Consume},
    },
};
use o3::mem::{self, slot};

pub mod domain;
pub mod pool;
pub mod provided;
pub mod scatter;

type Kept<'d> = storage::Shared<resident::State<'d>>;

pub struct Destination<'d>(MaybeUninit<Kept<'d>>);

impl<'d> Destination<'d> {
    pub const fn uninit() -> Self {
        Self(MaybeUninit::uninit())
    }

    pub fn try_retain<S: hold::raw::Retain<'d> + ?Sized>(
        &mut self,
        view: buffer::View<'_, S>,
        budget: resident::Budget<'d, S::Payer>,
    ) -> Result<slot::Occupied<'_, Kept<'d>>, hold::Error> {
        S::try_retain(view, budget, slot::Vacant::new(&mut self.0))
    }

    pub fn try_share<S: hold::raw::Retain<'d> + ?Sized>(
        &mut self,
        view: buffer::View<'_, S>,
        budget: resident::Budget<'d, S::Payer>,
        limit: usize,
    ) -> Result<Option<slot::Occupied<'_, Kept<'d>>>, hold::Error> {
        let out = slot::Vacant::new(&mut self.0);
        Ok(S::try_share(view, budget, Bound::new(limit), out)
            .map_err(mem::Rejected::discard)?
            .continue_value())
    }
}

pub struct Label;

impl cut::Lead for Label {
    const TEXT: &'static str = "p+";
}

#[derive(Debug)]
pub enum PageError {
    Header(alloc::Error),
    Assembly(assembly::Error),
    Ranges(ranges::Error<u16>),
    Reserve(TryReserveError),
}

impl From<ranges::Error<u16>> for PageError {
    fn from(error: ranges::Error<u16>) -> Self {
        Self::Ranges(error)
    }
}

impl From<TryReserveError> for PageError {
    fn from(error: TryReserveError) -> Self {
        Self::Reserve(error)
    }
}

impl From<alloc::Error> for PageError {
    fn from(error: alloc::Error) -> Self {
        Self::Header(error)
    }
}

impl From<assembly::Error> for PageError {
    fn from(error: assembly::Error) -> Self {
        Self::Assembly(error)
    }
}

pub struct Trailer<'a, 'id, const N: usize>(pub &'a [u8; N], pub scope::Range<'id>);

impl<'a, 'id, const N: usize> TryFrom<scope::View<'a, 'id>> for Trailer<'a, 'id, N> {
    type Error = consume::Error;

    fn try_from(view: scope::View<'a, 'id>) -> Result<Self, Self::Error> {
        let bytes = view.as_slice();
        let Some((prefix, tail)) = bytes.split_last_chunk::<N>() else {
            let need = NonZero::<usize>::MIN.saturating_add(N.saturating_sub(1));
            return Err(consume::Error::new(need, bytes.len()));
        };
        let Some(range) = scope::Source::select(view, prefix) else {
            unreachable!("prefix")
        };
        Ok(Self(tail, range))
    }
}

pub struct Bounds<'a> {
    pub range: (ops::Bound<usize>, ops::Bound<usize>),
    pub calls: &'a Cell<u16>,
}

impl ops::RangeBounds<usize> for Bounds<'_> {
    fn start_bound(&self) -> ops::Bound<&usize> {
        self.calls.set(self.calls.get() * 10 + 1);
        self.range.0.as_ref()
    }

    fn end_bound(&self) -> ops::Bound<&usize> {
        self.calls.set(self.calls.get() * 10 + 2);
        self.range.1.as_ref()
    }
}

impl Drop for Bounds<'_> {
    fn drop(&mut self) {
        self.calls.set(self.calls.get() * 10 + 3);
    }
}

#[derive(PartialEq, Eq)]
pub enum Reject {
    Requested,
}

pub struct Redirect {
    pub source: [u8; 3],
    pub target: storage::Shared,
}

impl Consume for Redirect {
    fn remaining(&self) -> usize {
        self.source.len()
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        self.target.try_consume(amount)
    }

    fn consume_max(&mut self, max: usize) -> usize {
        self.target.consume_max(max)
    }
}

pub struct Counted {
    pub bytes: [u8; 3],
    pub reads: Cell<Option<usize>>,
}

// SAFETY: the counter does not alter the original initialized bytes or their extent.
unsafe impl buffer::raw::Source for Counted {}

pub struct Resident<'a> {
    pub bytes: usize,
    pub reads: &'a Cell<usize>,
}

impl buffer::Residency for Resident<'_> {
    fn resident(&self) -> usize {
        self.reads.set(self.reads.get() + 1);
        self.bytes
    }
}

impl hold::raw::Slice for Counted {
    fn try_admit(view: buffer::View<'_, Self>) -> Result<(), hold::Error> {
        let _header = view.try_get(0..2)?;
        Ok(())
    }
}

impl buffer::Residency for Counted {
    fn resident(&self) -> usize {
        self.bytes.len()
    }
}

impl AsRef<[u8]> for Counted {
    fn as_ref(&self) -> &[u8] {
        crate::common::bump(&self.reads);
        &self.bytes
    }
}

/// Local staging geometry and initialized bytes, independent of execution scope.
pub struct Local(pub staging::Layout);

impl Local {
    pub fn try_new() -> Result<Self, staging::Error> {
        let plan = staging::Plan::new(1, 8)?;
        staging::Layout::new(1, plan, 0, 12).map(Self)
    }

    pub fn try_pool<'d>(
        &self,
        budget: resident::Budget<'d>,
        account: bool,
    ) -> Result<staging::Pool<'d, ()>, resident::AllocError> {
        if account {
            staging::Pool::try_account(budget, self.0)
        } else {
            staging::Pool::try_new(budget, self.0)
        }
    }

    pub fn try_buf<'d>(
        &self,
        budget: resident::Budget<'d, ()>,
    ) -> Result<staging::Buf<'d, ()>, reserve::Error> {
        let pool = self
            .try_pool(budget.any(), false)
            .map_err(reserve::Error::Resident)?;
        let mut buf = staging::Buf::try_from(&pool)
            .map_err(resident::AllocError::Retain)
            .map_err(reserve::Error::Resident)?;
        buf.try_reserve(4)?;
        buf.write_slice(b"abcd")?;
        Ok(buf)
    }
}
