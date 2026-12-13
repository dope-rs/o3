use std::cell;

use crate::depot::arena::pool::{self, shared::Resident};

mod sealed;

pub use sealed::home::{Absent, Fixed, Home, Live, Slots, Staged, Stock, Storage, Ticket};
pub use sealed::store::Store;

#[derive(Debug)]
pub struct Header<T> {
    pub(in crate::depot::arena::pool) free: cell::Cell<*mut pool::raw::Entry<T>>,
    pub(in crate::depot::arena::pool) first: *mut pool::raw::Entry<T>,
    pub(in crate::depot::arena::pool) unissued_end: cell::Cell<*mut pool::raw::Entry<T>>,
}

impl<T> Header<T> {
    pub fn take(&self) -> Option<pool::raw::Unique<'_, T>> {
        Some(pool::raw::Vacant::new(self)?.reserve())
    }
}

impl<T> Header<Resident<T>> {
    pub fn vacancy(&self) -> Option<pool::raw::Vacant<'_, Resident<T>>> {
        pool::raw::Vacant::new(self)
    }
}
