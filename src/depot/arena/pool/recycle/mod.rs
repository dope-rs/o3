use std::{cell, mem, pin};

use crate::depot::arena::pool::{self, shared::Resident};

pub mod release;
mod sealed;

pub use sealed::store::Store;

/// Resets a pinned value in place before its slot is recycled.
pub trait Recycle {
    type Seed: Copy;
    type Release;

    fn from_seed(seed: Self::Seed) -> Self;
    fn recycle(self: pin::Pin<&mut Self>) -> Self::Release;
}

#[derive(Debug)]
pub struct Header<T, C = ()> {
    pub(in crate::depot::arena::pool) free: cell::Cell<*mut pool::raw::Entry<T, C>>,
    pub(in crate::depot::arena::pool) context: mem::ManuallyDrop<C>,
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
