//! Allocation accounting tied to a stable generative lifetime root.

use std::{convert::Infallible, marker, mem::ManuallyDrop, num, ops::ControlFlow};

use crate::{
    base::cell::region,
    buffer::{
        bytes::bounded,
        pool::{self, owners},
        storage::{self, alloc},
        write::consume,
    },
    mem::{credit, rc},
};

pub use exact::Exact;
pub use state::State;
pub(in crate::buffer) use state::{Backing, Kind};

pub mod bound;
pub mod staging;
pub mod write;

mod exact;
mod state;

/// One stable resident-accounting counter reused across generative regions.
#[derive(Debug)]
pub struct Domain {
    capacity: usize,
    resident: crate::mem::raw::Account<true>,
}

impl Default for Domain {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::alloc::Blank for Domain {
    const BLANK: Self = Self::new();
}

impl Domain {
    pub const fn new() -> Self {
        Self {
            capacity: 0,
            resident: crate::mem::raw::Account::new(0),
        }
    }
}

const _: () = assert!(size_of::<Domain>() == size_of::<usize>() * 2);

/// A one-word authorization naming one exact stable accounting counter.
/// Credits measure retained payload capacity, excluding allocator metadata and padding.
/// Retaining a pool slot can reserve credits without allocating another backing.
#[derive(Debug)]
pub struct Budget<'d, P = Any> {
    core: (&'d Domain, marker::PhantomData<region::Identity<'d, 0, P>>),
}

#[derive(Debug)]
pub enum Any {}

pub trait Payer: Unpin {}

impl Payer for () {}

impl<P: Unpin, N: Unpin> Payer for (P, N) {}

impl<const ID: u8, P: Unpin> Payer for region::Rank<ID, P> {}

pub(in crate::buffer) trait Apart {}

impl Apart for Option<storage::raw::Tag> {}

impl<L> Apart for Option<owners::Edge<owners::Plain<L>, pool::Borrowed<'_>>> where
    owners::Plain<L>: crate::buffer::raw::Backing
{
}

impl<P> Clone for Budget<'_, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Copy for Budget<'_, P> {}

impl<'d, P> Budget<'d, P> {
    pub fn capacity(self) -> usize {
        self.core.0.capacity
    }

    pub fn resident(self) -> usize {
        self.core.0.resident.get()
    }

    pub const fn any(self) -> Budget<'d> {
        Budget {
            core: (self.core.0, marker::PhantomData),
        }
    }
}

pub(in crate::buffer) trait Admission {
    type Declined;

    fn check(&self, _: Budget<'_>, _: usize) -> ControlFlow<Self::Declined> {
        ControlFlow::Continue(())
    }
}

impl Admission for () {
    type Declined = Infallible;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindError {
    Unbound,
}

impl Domain {
    /// Activates an empty counter for the exact region carried by `proof`.
    pub fn try_budget<'d, P, N>(
        &'d mut self,
        capacity: usize,
        _: region::Seed<'d, P, N>,
    ) -> Result<Budget<'d, P>, Reuse> {
        if let Some(retained) = num::NonZero::new(self.resident.get()) {
            return Err(Reuse {
                retained,
                previous: self.capacity,
                requested: capacity,
            });
        }
        self.capacity = capacity;
        Ok(Budget {
            core: (self, marker::PhantomData),
        })
    }
}

impl<'d> Budget<'d> {
    pub(in crate::buffer) const fn core(self) -> &'d Domain {
        self.core.0
    }

    pub fn try_copy(
        self,
        source: &impl bounded::Source,
    ) -> Result<storage::Shared<State<'d>>, alloc::Error<credit::Error>> {
        match crate::buffer::raw::Slices::from_source(source) {
            Some(slices) => Ok(slices.try_init(self)?.into_buf().into()),
            None => Ok(storage::Shared::<State<'d>>::new()),
        }
    }

    pub fn try_charge(self, capacity: usize) -> Result<Charge<'d>, credit::Error> {
        if let Some(amount) = num::NonZero::new(capacity) {
            self.core()
                .resident
                .try_acquire(amount, self.core().capacity)?;
        }
        Ok(Charge {
            budget: self,
            capacity,
        })
    }

    /// # Safety
    /// Transfer exactly this counter's previously acquired credit once.
    pub(in crate::buffer) unsafe fn release(self, capacity: usize) {
        self.core().resident.refund(capacity);
    }
}

const _: () = assert!(size_of::<Budget<'static>>() == size_of::<usize>());
const _: () = assert!(size_of::<Option<Budget<'static>>>() == size_of::<Budget<'static>>());
const _: () = assert!(size_of::<Option<Budget<'static, ((), ())>>>() == size_of::<usize>());
const _: () = assert!(size_of::<Budget<'static, region::Rank<0, ()>>>() == size_of::<usize>());

/// One exact resident debit. The lifetime cannot be detached by safe code.
pub struct Charge<'d> {
    budget: Budget<'d>,
    capacity: usize,
}

impl Charge<'_> {
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn try_resize(&mut self, capacity: usize) -> Result<(), credit::Error> {
        let core = self.budget.core();
        if let Some(amount) = num::NonZero::new(capacity.saturating_sub(self.capacity)) {
            core.resident.try_acquire(amount, core.capacity)?;
            self.capacity = capacity;
        } else {
            self.truncate(capacity);
        }
        Ok(())
    }

    pub(in crate::buffer) fn truncate(&mut self, capacity: usize) {
        let capacity = capacity.min(self.capacity);
        self.budget.core().resident.refund(self.capacity - capacity);
        self.capacity = capacity;
    }
}

impl Drop for Charge<'_> {
    fn drop(&mut self) {
        self.truncate(0);
    }
}

impl<'d> From<Charge<'d>> for Budget<'d> {
    fn from(charge: Charge<'d>) -> Self {
        ManuallyDrop::new(charge).budget
    }
}

const _: () = assert!(size_of::<Charge<'static>>() == size_of::<usize>() * 2);
const _: () = assert!(size_of::<Option<Charge<'static>>>() == size_of::<Charge<'static>>());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocError {
    Capacity(consume::Error),
    Budget(credit::Error),
    Retain(rc::Error),
    Layout(pool::LayoutError),
    Exhausted(crate::alloc::Exhausted),
}

impl From<storage::AllocError<credit::Error>> for AllocError {
    fn from(error: storage::AllocError<credit::Error>) -> Self {
        match error {
            storage::AllocError::Capacity(error) => Self::Capacity(error),
            storage::AllocError::Exhausted(error) => Self::Exhausted(error),
            storage::AllocError::Budget(error) => Self::Budget(error),
        }
    }
}

impl From<alloc::Error<credit::Error>> for AllocError {
    fn from(error: alloc::Error<credit::Error>) -> Self {
        match error {
            alloc::Error::Budget(error) => Self::Budget(error),
            alloc::Error::Allocation(error) => Self::Exhausted(error),
        }
    }
}

/// A preceding generation still owns resident credit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reuse {
    pub retained: num::NonZero<usize>,
    pub previous: usize,
    pub requested: usize,
}

const _: () = assert!(size_of::<Reuse>() == size_of::<usize>() * 3);
