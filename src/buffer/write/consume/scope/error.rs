use std::num::NonZero;

use crate::buffer::storage::range;

/// A prefix rejected before its source can advance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Maximum { count: NonZero<usize>, maximum: u32 },
    Range(range::Error),
}
