use crate::base::num::bounded;

mod sealed;

pub use sealed::tables::{Occupied, Table, Vacant};

type Id = bounded::U64<0, { u64::MAX >> 2 }>;

pub trait Hash {
    fn hash(&self, id: &Id) -> u64;
}
