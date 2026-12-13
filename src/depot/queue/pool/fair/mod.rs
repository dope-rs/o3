//! Region-owned FIFO lanes with fair unit admission embedded in their sidecars.

use std::cell;

use crate::{
    base::cell::region,
    depot::{self, capacity, queue::pool},
};

pub mod credit;
mod sealed;

pub use sealed::{
    bindings::{Binding, Front, Lanes, Permit},
    members::{Cursor, Member, PushError, Table},
};

type Gate<'d, const ID: u8 = 0> = region::Token<region::Identity<'d, ID>>;
type Slot<S> = cell::UnsafeCell<depot::raw::QueueSlot<State<S>>>;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Error {
    ZeroLanes { capacity: usize },
    TooFewSlots { capacity: usize, lanes: usize },
    Capacity(capacity::Error),
}

pub struct State<S> {
    value: S,
    held: cell::Cell<capacity::Count>,
}

impl<S: Default> pool::Init for Slot<S> {
    fn init() -> Self {
        Self::new(depot::raw::QueueSlot::new(State {
            value: S::default(),
            held: cell::Cell::new(capacity::Count::EMPTY),
        }))
    }
}

impl<S> State<S> {
    pub const fn value(&self) -> &S {
        &self.value
    }
}
