use o3::depot::map::keyed::exact;
use std::{cell::Cell, num::NonZero};

pub mod planes;
pub mod resident;
pub mod slab;

#[derive(Clone, Copy, Debug)]
pub struct Shifted<'a, const RESTORED: usize>(pub Option<&'a Cell<usize>>);

impl<const RESTORED: usize> exact::Index for Shifted<'_, RESTORED> {
    fn index(self) -> usize {
        self.0.map_or(RESTORED, Cell::get)
    }

    fn word(self) -> NonZero<u64> {
        NonZero::<u64>::MIN
    }

    fn key(_: exact::Stored<Self>) -> Self {
        Self(None)
    }
}
