use crate::{alloc, depot::heap};

pub mod raw;
mod sealed;

pub use sealed::fair::{Fair, FairError, Pending, Priorities, Resident, State, Ticket};
pub use sealed::queues::{Queues, Selected};

type Storage<K, P, R, X, C, const D: bool> =
    alloc::raw::Block<heap::raw::Capacity<(K, P), u32, R, C, D>, u32, X>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<K> {
    OutOfRange { key: K, capacity: usize },
    Conflict { requested: K, current: K },
}
