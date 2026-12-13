use std::num;

/// A credit request that exceeds the ledger's remaining capacity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Error {
    pub requested: num::NonZero<usize>,
    pub available: usize,
}

impl Error {
    pub(crate) const ONE: Self = Self::new(num::NonZero::<usize>::MIN, 0);

    pub(crate) const fn new(amount: num::NonZero<usize>, spare: usize) -> Self {
        Self {
            requested: amount,
            available: spare,
        }
    }

    pub const fn into_parts(self) -> (num::NonZero<usize>, usize) {
        (self.requested, self.available)
    }
}

const _: () = assert!(core::mem::size_of::<Error>() == core::mem::size_of::<usize>() * 2);
const _: () =
    assert!(core::mem::size_of::<Result<(), Error>>() == core::mem::size_of::<usize>() * 2);
