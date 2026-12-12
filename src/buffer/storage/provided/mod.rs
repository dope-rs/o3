use crate::buffer::{self, resident, write::consume};
use std::{cell::Cell, num::NonZero};

pub mod account;
pub mod native;
pub mod raw;
mod sealed;
pub(super) use sealed::Sealed;
pub mod view;

type Loan<'d, L = Cell<u32>> = raw::Slice<&'d mut [u8], raw::Owner<'d, raw::Open, L>>;

/// Mutable provided storage preserving its owner through splitting and freezing.
pub trait Mutable<'d>:
    buffer::raw::Split
    + buffer::raw::Freeze<Output: Frozen<'d, Payer = Self::Payer, Account = Self::Account>>
{
    type Payer;
    type Account: AsRef<[u8]> + buffer::Residency;
    type Prefix<'a>: Mutable<'d, Payer = Self::Payer, Account = Self::Account>
    where
        Self: 'a;

    fn try_take(&mut self, amount: NonZero<usize>) -> Result<Self::Prefix<'_>, consume::Error>;
}

/// Frozen provided storage retaining its original backing.
pub trait Frozen<'d>: buffer::raw::Source + buffer::Residency {
    type Payer;
    type Account: AsRef<[u8]> + buffer::Residency;
    fn try_account(
        &self,
        budget: resident::Budget<'d, Self::Payer>,
    ) -> Result<Self::Account, account::Cause>;
}
