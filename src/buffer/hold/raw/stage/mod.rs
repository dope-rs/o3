use std::convert::Infallible;

use crate::buffer::{
    hold,
    resident::{self, staging::Buf},
};

mod sealed;
pub(super) use sealed::Sealed;

pub trait Stage<'d>: Sealed + Sized + Unpin {
    type Payer: resident::Payer;
    type Staged: Copy + Unpin;

    fn staged(&self, proof: &Self::Staged) -> &Buf<'d, Self::Payer>;
    fn staged_mut(&mut self, proof: &Self::Staged) -> &mut Buf<'d, Self::Payer>;
}

impl<'d, P: resident::Payer> Stage<'d> for hold::raw::Empty<'d, P> {
    type Payer = P;
    type Staged = Infallible;

    fn staged(&self, proof: &Infallible) -> &Buf<'d, P> {
        match *proof {}
    }

    fn staged_mut(&mut self, proof: &Infallible) -> &mut Buf<'d, P> {
        match *proof {}
    }
}

impl<'d, P: resident::Payer> Stage<'d> for Buf<'d, P> {
    type Payer = P;
    type Staged = ();

    fn staged(&self, _: &()) -> &Self {
        self
    }

    fn staged_mut(&mut self, _: &()) -> &mut Self {
        self
    }
}
