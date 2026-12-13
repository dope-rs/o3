//! Fixed-domain insertion-ordered round-robin membership.

use std::cell::Cell;

use crate::depot::{self, queue::links};

mod sealed;
pub mod set;

pub(super) use sealed::joins::Join;
pub use sealed::{
    anchored::{
        Allocation, Anchored, Peek, Pick, Turn,
        entries::{Grant, Member, Reservation},
        owners::{Lane, Owners},
    },
    heads::Head,
    ranked::{
        Dual, Policy, Priority, Rotation, Table,
        entry::{Entry, Remaining},
        plan::{Error, Fill, Part, Plan, Vacant},
    },
};

type Value<T> = depot::raw::Node<Cell<Option<T>>>;
type Track = depot::raw::Node<links::raw::Chain>;

/// The first admission failed against this allocation's exact domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bounds {
    Slot(depot::Bounds),
    Lane(depot::Bounds),
}

impl From<depot::Bounds> for Bounds {
    fn from(cause: depot::Bounds) -> Self {
        Self::Slot(cause)
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(in crate::depot::queue::round) struct Position {
    pub lane: links::Index,
    pub index: links::Index,
}

pub mod values;
