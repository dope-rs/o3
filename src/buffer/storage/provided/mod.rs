use crate::{
    alloc::tail,
    base::cell::region,
    buffer::{self, resident, write::consume},
};
use std::{cell::Cell, mem::MaybeUninit, num::NonZero};

pub mod account;
mod mode;
pub mod native;
pub mod raw;
mod sealed;
pub mod view;

pub(super) use mode::Mode;
pub(super) use sealed::Sealed;
use sealed::batch;

type Active<'a, C, S, T, N> = tail::raw::View<'a, sealed::Header<C, S>, T, N>;
type Inactive<C, S, T, N> = tail::raw::Block<sealed::Header<C, MaybeUninit<S>>, MaybeUninit<T>, N>;
type Loan<'d, L = Cell<u32>> = raw::Slice<&'d mut [u8], raw::Owner<'d, raw::Open, L>>;

#[repr(transparent)]
pub struct Roots<'d, A: Arenas + 'd>(pub A::Roots<'d>);

pub trait Arenas: batch::Batch {
    fn scope<S, R>(
        &mut self,
        state: &mut S,
        run: impl for<'d> FnOnce(region::Seed<'d>, Roots<'d, Self>, &'d mut S) -> R,
    ) -> R {
        region::Seed::scope(&mut (self, state), |seed, (arenas, state)| {
            let (roots, terminal) = arenas.activate(batch::Key);
            let result = run(seed, Roots(roots), state);
            terminal.for_each(drop);
            result
        })
    }
}

impl<A: batch::Batch> Arenas for A {}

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
