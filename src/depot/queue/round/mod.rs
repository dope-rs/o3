//! Fixed-domain insertion-ordered round-robin membership.

use crate::depot::queue::{indexed, links};

pub mod phase;
pub mod raw;
pub mod set;

/// The first admission failed against this allocation's exact domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bounds {
    Slot { index: usize, capacity: usize },
    Lane { index: usize, capacity: usize },
}

impl From<indexed::Bounds> for Bounds {
    fn from(cause: indexed::Bounds) -> Self {
        Self::Slot {
            index: cause.index,
            capacity: cause.capacity,
        }
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(in crate::depot::queue::round) struct Position {
    pub lane: links::Index,
    pub index: links::Index,
}

pub mod values;
