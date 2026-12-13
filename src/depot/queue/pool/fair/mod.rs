//! Region-owned FIFO lanes with fair unit admission embedded in their sidecars.

use std::{cell, marker, num::NonZero};

use crate::{
    alloc,
    base::cell::region,
    depot::{self, capacity, queue::pool},
};

pub mod credit;
pub mod raw;

type Gate<'d, const ID: u8 = 0> = region::Token<region::Identity<'d, ID>>;
type Slot<S> = cell::UnsafeCell<depot::raw::QueueSlot<State<S>>>;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Error {
    ZeroLanes { capacity: usize },
    TooFewSlots { capacity: usize, lanes: usize },
    Capacity(capacity::Error),
}

pub struct State<S> {
    value: S,
    held: cell::Cell<capacity::Count>,
    index: capacity::Count,
}

impl<S: Default> pool::Init<NonZero<u32>> for Slot<S> {
    fn init(index: capacity::Count) -> Self {
        Self::new(depot::raw::QueueSlot::new(State {
            index,
            value: S::default(),
            held: cell::Cell::new(capacity::Count::EMPTY),
        }))
    }
}

impl<S> State<S> {
    pub const fn value(&self) -> &S {
        &self.value
    }
}

pub struct Lanes<'d, T, S = ()> {
    inner: depot::raw::QueueBlock<T, Slot<S>, NonZero<u32>>,
    domain: marker::PhantomData<*mut &'d Gate<'d>>,
}

impl<'d, T, S> Lanes<'d, T, S> {
    pub fn try_new(plan: pool::Plan<NonZero<u32>>, _: &Gate<'d>) -> Result<Self, alloc::Error>
    where
        S: Default,
    {
        Ok(Self {
            inner: plan.try_block()?,
            domain: marker::PhantomData,
        })
    }

    /// The admitted nonzero extent of this owner's immutable lane domain.
    pub const fn capacity(&self) -> NonZero<u32> {
        self.inner.count()
    }

    pub fn bind(&self, lane: usize) -> Option<raw::Binding<'_, 'd, T, S>> {
        let slot = self.inner.slots().get(lane)?;
        Some(raw::Binding { owner: self, slot })
    }
}

const _: () =
    assert!(std::mem::size_of::<Lanes<'static, u64>>() == 5 * std::mem::size_of::<usize>());
