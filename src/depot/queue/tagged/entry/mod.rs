use crate::depot::queue::indexed::lanes;
use crate::depot::{capacity, queue::links};

/// The original input and state that rejected a node operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<C = capacity::Count> {
    Index {
        index: usize,
        capacity: C,
    },

    Linked {
        index: links::Index,
        previous: u32,
        next: u32,
    },
}

pub(in crate::depot) fn optional<T, C>(
    slot: Result<T, Error<C>>,
) -> Result<Option<T>, lanes::entry::Error<C>> {
    match slot {
        Ok(slot) => Ok(Some(slot)),
        Err(Error::Linked { .. }) => Ok(None),
        Err(Error::Index { index, capacity }) => Err(lanes::entry::Error { index, capacity }),
    }
}

const _: () = assert!(size_of::<Error<std::num::NonZero<u32>>>() <= size_of::<Error>());

mod linked;
mod vacant;
pub use linked::Linked;
pub use vacant::Vacant;
