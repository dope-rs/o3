//! Values and proofs independent of allocation and resource ownership.

pub mod cell;
pub mod marker;
pub mod num;
pub mod time;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zero;

/// One of two owned values.
#[derive(Debug)]
pub enum Either<L, R> {
    Left(L),
    Right(R),
}

impl<L, R> From<L> for Either<L, R> {
    fn from(value: L) -> Self {
        Self::Left(value)
    }
}
