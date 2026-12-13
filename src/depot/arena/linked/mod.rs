//! Compact external forward-chain states over one exact fixed node store.

use crate::depot;

pub mod chain;
pub mod fifo;
pub mod head;
pub mod raw;
pub mod row;

pub use sealed::batches::{Batch, Fixed, Released, Row};
pub use sealed::grants::{Binding, Grant, Grants, Group};
pub use sealed::iter::Iter;
pub use sealed::stacks::{Drain, Entry, Pending, Push, Record, Reservation, Scan, Stacks};

/// A closed owner retaining the exact store, accounting policy, and return rights.
pub trait Source<T>: Sealed<T> {
    const TRACK: bool = true;
    fn store(&self) -> &raw::Store<T>;
}

pub(in crate::depot) use sealed::Sealed;
mod sealed;

/// Both retained capabilities belong to the same exact linked Store and slot namespace.
/// Their native phases, lifetimes, and sole return rights remain unchanged until consumption.
#[derive(Debug)]
pub enum Same {}

/// The retained exclusive Reserve borrow owns at least one unconsumed reserved slot credit.
/// That exact credit remains available until the proof is consumed.
#[derive(Debug)]
pub enum Available {}

impl depot::raw::Sealed for Same {}
impl depot::raw::Sealed for Available {}
