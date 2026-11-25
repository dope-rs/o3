//! Fixed-domain insertion-ordered round-robin membership.

pub use lanes::{Lanes, group::Group, lane::Lane};
pub use location::{Location, idle::Idle, linked::Linked};
pub use slot::Slot;
pub use snapshot::{Snapshot, front::Front, place::Place, turn::Turn};

use crate::depot::{arena::slab, queue::links};

mod join;
pub mod phase;
pub mod set;
pub use join::Join;

pub(super) type NodeJoin<'a, T> =
    Join<'a, [crate::depot::raw::Node<T>], [crate::depot::raw::Node<links::Chain>]>;

/// The first admission failed against this allocation's exact domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bounds {
    Slot { index: usize, capacity: usize },
    Lane { index: usize, capacity: usize },
}

impl From<crate::depot::queue::indexed::shared::Bounds> for Bounds {
    fn from(cause: crate::depot::queue::indexed::shared::Bounds) -> Self {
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

mod lanes;
mod location;
mod slot;
mod snapshot;
pub mod values;

/// Generation-addressed residents and their insertion-ordered fair schedule.
pub struct Set<T, Tag = (), const MAX: u32 = { u32::MAX }> {
    values: slab::Store<T, Tag, MAX>,
    order: set::Order<Tag>,
}
