use std::{convert, marker};

use crate::depot::arena::slab::{self, key::cycle};
use cycle::Policy;

mod sealed;
pub(in crate::depot) use sealed::Sealed;

pub trait Mode: Sealed {
    type Busy: Copy + Eq;
    type Cycle: Policy;
    const TAKEN: slab::State<Self::Busy, <Self::Cycle as Policy>::Retired>;
    const REENTRANT: bool;
}

pub struct Exclusive<const RECYCLE: bool = false, L = convert::Infallible>(
    marker::PhantomData<fn() -> L>,
);

impl<const RECYCLE: bool, L: Copy + Eq> Mode for Exclusive<RECYCLE, L>
where
    cycle::Mode<RECYCLE>: Policy,
{
    type Busy = L;
    type Cycle = cycle::Mode<RECYCLE>;
    const TAKEN: slab::State<Self::Busy, <Self::Cycle as Policy>::Retired> = slab::State::Occupied;
    const REENTRANT: bool = false;
}

impl<const RECYCLE: bool, L> Sealed for Exclusive<RECYCLE, L> {}

pub struct Interior<const RECYCLE: bool = false>;

impl<const RECYCLE: bool> Mode for Interior<RECYCLE>
where
    cycle::Mode<RECYCLE>: Policy,
{
    type Busy = ();
    type Cycle = cycle::Mode<RECYCLE>;
    const TAKEN: slab::State<Self::Busy, <Self::Cycle as Policy>::Retired> = slab::State::Busy(());
    const REENTRANT: bool = true;
}

impl<const RECYCLE: bool> Sealed for Interior<RECYCLE> {}

/// The backing slot is allocated; payload occupancy remains dynamically checked.
pub struct Allocated;
