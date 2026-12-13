//! Copy payloads whose initialization and lane membership have one owner.

use std::{cell::Cell, mem, num::NonZero, ops::ControlFlow};

use crate::{
    alloc::{self, plane},
    base::num::bounded,
    depot::{
        self, capacity,
        queue::{At, links, resident, round},
    },
};

mod sealed;

use sealed::slots::Role;
pub use sealed::slots::{Lane, Slot, Snapshot};

type Capacity<T> = resident::Capacity<Cell<Option<T>>, (), Cell<links::Index>>;
type Block<T> = alloc::raw::Block<Capacity<T>, (), alloc::raw::Initialized, round::Value<T>>;

/// Closed ownership of resident payloads and insertion-ordered fair lanes.
pub struct Values<T: Copy, const G: usize, const N: usize = 0> {
    pub(super) block: Block<T>,
    pub(super) groups: [links::raw::Cycle; G],
}

fn try_block<T: Copy>(
    count: capacity::Count,
    lanes: NonZero<u32>,
) -> Result<Block<T>, alloc::Error> {
    const {
        assert!(mem::align_of::<round::Value<T>>() >= mem::align_of::<round::Track>());
        assert!(mem::align_of::<round::Track>() >= mem::align_of::<Cell<links::Index>>());
    }
    let extent = Capacity::try_layout(count, lanes)?;
    let mut fill = alloc::raw::Uninit::try_new(extent)?.fill::<(plane::Root, plane::Extra)>();
    let memory = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) => {
                let index = links::Index::ordinal(vacant.index());
                vacant.insert((
                    round::Value::vacant(Cell::new(None), index, None),
                    Cell::new(links::Index::ZERO),
                ))
            }
            ControlFlow::Break(memory) => break memory,
        };
    };
    Ok(resident::seed::<false, _, _>(memory.fill::<plane::Tail>()).finish(()))
}

impl<T: Copy, const G: usize> Values<T, G> {
    pub fn try_new(capacity: usize, lanes: NonZero<usize>) -> Result<Self, alloc::Error> {
        let count = capacity::Count::try_count(capacity, alloc::Overflow)?;
        let lanes = capacity::Count::try_narrow(lanes, alloc::Overflow)?;
        Self::build(count, lanes)
    }
}

impl<T: Copy, const G: usize, const N: usize> Values<T, G, N> {
    pub fn try_fixed(capacity: usize) -> Result<Self, alloc::Error> {
        let count = capacity::Count::try_count(capacity, alloc::Overflow)?;
        let lanes = const { capacity::Limit::<N>::fixed::<N>().count() };
        Self::build(count, lanes)
    }

    fn build(count: capacity::Count, lanes: NonZero<u32>) -> Result<Self, alloc::Error> {
        const { assert!(G != 0, "round lanes require an active group") };
        Ok(Self {
            block: try_block(count, lanes)?,
            groups: [const { links::raw::Cycle::new() }; G],
        })
    }

    pub fn try_slot(&self, index: usize) -> Result<At<'_, Self, Slot>, depot::Bounds> {
        Slot.try_at(self, index)
    }

    pub fn slot(
        source: depot::raw::Proof<(&Self, links::Index), capacity::Physical>,
    ) -> At<'_, Self, Slot> {
        Slot.at(source)
    }

    pub fn try_lane(&self, index: usize) -> Result<At<'_, Self, Lane>, round::Bounds> {
        Lane.try_at(self, index).map_err(round::Bounds::Lane)
    }

    pub fn lane<const MAX: u32>(&self, index: bounded::raw::U32<0, MAX>) -> At<'_, Self, Lane> {
        Lane.at(self, index)
    }

    pub fn try_head(
        &mut self,
        lane: usize,
    ) -> Result<Option<round::Head<'_, T, G, N>>, round::Bounds> {
        Ok(round::Head::front(&self.try_lane(lane)?))
    }

    /// Retains the group's current turn. Popping it advances to the next active lane.
    pub fn active<const GROUP: usize>(&mut self) -> Option<round::Head<'_, T, G, N, true>> {
        const { assert!(GROUP < G, "group") };
        round::Head::active::<GROUP>(self)
    }
}

const _: () = {
    assert!(mem::size_of::<round::Track>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Cell<links::Index>>() == mem::size_of::<u32>());
    assert!(mem::size_of::<At<'_, Values<(), 1>, Slot>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Snapshot<'_, (), 1>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Snapshot<'_, (), 1>>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<At<'_, Values<(), 1>, Lane>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<At<'_, Values<(), 1>, Lane>>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<round::Head<'_, (), 1>>() == 2 * mem::size_of::<usize>());
};
