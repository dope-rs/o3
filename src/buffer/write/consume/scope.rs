use std::num::NonZero;

use crate::buffer::storage::range;

/// A prefix rejected before its source can advance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Maximum { count: NonZero<usize>, maximum: u32 },
    Range(range::Error),
}

#[derive(Debug)]
pub struct Prefix<const MAX: u32> {
    pub(in crate::buffer) start: u32,
    pub(in crate::buffer) end: NonZero<u32>,
}

impl<const MAX: u32> Prefix<MAX> {
    pub const fn count(&self) -> NonZero<u32> {
        self.end
    }
}
