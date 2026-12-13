//! Allocation accounting tied to a stable generative lifetime root.

use std::{convert::Infallible, num, ops::ControlFlow};

use crate::{
    base::cell::region,
    buffer::{
        pool::{self, owners},
        storage::{self, alloc},
        write::consume,
    },
    mem::{credit, rc},
};

pub(in crate::buffer) use sealed::state::{Backing, Kind};
pub use sealed::{
    budget::{Budget, Charge, Domain},
    exact::Exact,
    state::State,
};

pub mod bound;
mod sealed;
pub mod staging;
pub mod write;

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
            storage::AllocError::Alloc(error) => error.into(),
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
