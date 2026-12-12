use std::num::NonZero;

use crate::depot::map::keyed::{
    Cell, Homes, Store,
    linked::{Link, Table},
    pool::{Held, Pool},
};

pub trait Hold<P: Pool, S, B, const M: usize>: Sized {
    /// # Safety
    /// The record at `slot` is listed in this table.
    unsafe fn hold(&mut self, slot: NonZero<u32>) -> Held<'_, Self>;
}

impl<P: Pool, S: Store<Option<Link>>, B, const M: usize> Hold<P, S, B, M> for Table<P, S, B, M>
where
    P::Record: Cell + Homes<M>,
{
    unsafe fn hold(&mut self, slot: NonZero<u32>) -> Held<'_, Self> {
        Held::of(self, slot)
    }
}
