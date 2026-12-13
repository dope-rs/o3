mod chain;
mod cycle;
mod detached;
mod list;
mod rows;

pub use chain::Chain;
pub use cycle::Cycle;
pub use detached::Detached;
pub use list::List;
pub use rows::Rows;

#[derive(Debug)]
pub(in crate::depot) enum Insertion {
    First,
    Following,
}

use std::{marker::PhantomData, num::NonZero};

use crate::{
    base::cell::region,
    depot::{
        self,
        queue::{links, tagged, tagged::shape},
    },
};

type Brand<'d, P> = PhantomData<*mut (&'d (), P)>;
type Count = NonZero<u32>;
#[repr(transparent)]
pub struct Key<'d, P>(links::Index, Brand<'d, P>);

impl<P> Copy for Key<'_, P> {}

impl<P> Clone for Key<'_, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Key<'_, P> {
    pub const fn index(self) -> links::Index {
        self.0
    }
}

#[repr(transparent)]
pub struct Scope<'d, P>(Count, Brand<'d, P>);

pub struct Plan<'d, P, H = ()> {
    capacity: Count,
    heads: Count,
    brand: Brand<'d, (P, H)>,
}

impl<'d, P> Scope<'d, P> {
    pub fn new<N>(capacity: Count, _: region::Seed<'d, P, N>) -> (Self, Plan<'d, P>) {
        let plan = Plan {
            capacity,
            heads: Count::MIN,
            brand: PhantomData,
        };
        (Self(capacity, PhantomData), plan)
    }

    pub const fn capacity(&self) -> Count {
        self.0
    }

    pub fn get(&self, index: usize) -> Option<Key<'d, P>> {
        let index = links::Index::within(index, self.0.get())?;
        Some(unsafe { self.key(index) })
    }

    pub(in crate::depot::queue) unsafe fn key(&self, index: links::Index) -> Key<'d, P> {
        Key(index, PhantomData)
    }
}

impl<'d, P> Plan<'d, P> {
    pub fn try_heads<Q>(
        self,
        heads: depot::raw::Heads<'d, Q>,
    ) -> Result<Plan<'d, P, depot::raw::Published<'d, Q>>, shape::Error<Count, Count>> {
        let shape = tagged::Domain::<[Chain], _, _>::try_from(self.capacity, heads.capacity())?;
        Ok(Plan {
            capacity: shape.capacity(),
            heads: shape.lanes(),
            brand: PhantomData,
        })
    }
}

#[repr(transparent)]
pub struct Head<H>(links::Index, PhantomData<*mut H>);

impl From<()> for Head<()> {
    fn from((): ()) -> Self {
        Self(links::Index::ZERO, PhantomData)
    }
}

impl<'d, Q> From<depot::raw::Published<'d, Q>> for Head<depot::raw::Published<'d, Q>> {
    fn from(index: depot::raw::Published<'d, Q>) -> Self {
        Self(links::Index::from(index.position()), PhantomData)
    }
}

const _: () = assert!(size_of::<Option<Key<'static, ()>>>() == size_of::<u32>());
