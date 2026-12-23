use crate::proof::{self, range};
use std::num;

/// how many rows a map may have
#[derive(Debug)]
pub enum Probing {}

impl Probing {
    pub const LIMIT: u64 = 1 << 30;
}

impl proof::Decree for Probing {}
impl range::Clause for Probing {
    const LOW: u64 = 0;
    const HIGH: u64 = Self::LIMIT;
}

pub(crate) struct Radius {
    power: range::Fitted<num::NonZeroU32, range::Between<1, { Radius::LIMIT }>>,
}

impl Radius {
    pub(crate) const LIMIT: u64 = Probing::LIMIT * 2;

    pub(crate) fn new(rows: range::Fitted<u32, Probing>) -> Self {
        Self {
            power: range::Between::paired(rows),
        }
    }

    pub(crate) fn count(
        &self,
    ) -> range::Fitted<num::NonZeroU32, range::Between<1, { Radius::LIMIT }>> {
        self.power
    }
}

const _: () = {
    assert!(size_of::<range::Fitted<u32, Probing>>() == 4);
    assert!(size_of::<Option<Radius>>() == 4);
};
