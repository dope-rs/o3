//! Copy payloads whose initialization and lane membership have one owner.

use std::{cell::Cell, mem, num::NonZero, ops::ControlFlow};

use crate::{
    alloc::{self, plane},
    base::num::bounded,
    depot::{
        self, capacity, index,
        queue::{indexed, links, resident, round},
    },
};

type Capacity<T> = resident::Capacity<Cell<Option<T>>, (), Cell<links::Index>>;
type Block<T> =
    alloc::raw::Block<Capacity<T>, (), alloc::raw::Initialized, depot::raw::Node<Cell<Option<T>>>>;

/// Closed ownership of resident payloads and insertion-ordered fair lanes.
pub struct Values<T: Copy, const G: usize, const N: usize = 0> {
    pub(super) block: Block<T>,
    pub(super) groups: [links::raw::Cycle; G],
}

/// One resident admitted by the owner that controls its initialization.
pub struct Slot<'a, T: Copy, const G: usize, const N: usize = 0> {
    pub(super) owner: &'a Values<T, G, N>,
    pub(super) index: links::Index,
}

/// One lane admitted against its original owner's extent.
pub struct Lane<'a, T: Copy, const G: usize, const N: usize = 0> {
    pub(super) owner: &'a Values<T, G, N>,
    pub(super) index: links::Index,
}

/// An admitted resident and lane whose membership may change before use.
pub struct Snapshot<'a, T: Copy, const G: usize, const N: usize = 0> {
    pub(super) owner: &'a Values<T, G, N>,
    pub(super) position: round::Position,
}

impl<T: Copy, const G: usize> Values<T, G> {
    pub fn try_new(capacity: usize, lanes: NonZero<usize>) -> Result<Self, alloc::Error> {
        const {
            assert!(G != 0, "round lanes require an active group");
            assert!(
                mem::align_of::<depot::raw::Node<Cell<Option<T>>>>()
                    >= mem::align_of::<depot::raw::Node<links::raw::Chain>>()
            );
            assert!(
                mem::align_of::<depot::raw::Node<links::raw::Chain>>()
                    >= mem::align_of::<Cell<links::Index>>()
            );
        }
        let count = capacity::Count::try_count(capacity, alloc::Overflow)?;
        let lanes = capacity::Count::try_narrow(lanes, alloc::Overflow)?;
        let extent = Capacity::try_layout(count, lanes)?;
        let mut fill = alloc::raw::Uninit::try_new(extent)?.fill::<(plane::Root, plane::Extra)>();
        let memory = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let index = vacant.index() as u32;
                    vacant.insert((
                        depot::raw::Node::vacant(Cell::new(None), index, links::Index::END),
                        Cell::new(links::Index::from(NonZero::<u32>::MIN)),
                    ))
                }
                ControlFlow::Break(memory) => break memory,
            };
        };
        let mut fill = memory.fill::<plane::Tail>();
        loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let index = vacant.index() as u32;
                    vacant.insert(depot::raw::Node::vacant(
                        links::raw::Chain::new(),
                        index,
                        links::Index::END,
                    ))
                }
                ControlFlow::Break(memory) => {
                    return Ok(Self {
                        block: memory.finish(()),
                        groups: [const { links::raw::Cycle::new() }; G],
                    });
                }
            };
        }
    }
}

impl<T: Copy, const G: usize, const N: usize> Values<T, G, N> {
    pub fn try_fixed(capacity: usize) -> Result<Self, alloc::Error> {
        const { assert!(N != 0 && N <= u32::MAX as usize, "lanes") };
        let Values { block, groups } =
            Values::<T, G>::try_new(capacity, NonZero::<usize>::MIN.saturating_add(N - 1))?;
        Ok(Self { block, groups })
    }

    pub fn try_slot(&self, index: usize) -> Result<Slot<'_, T, G, N>, indexed::Bounds> {
        Ok(Slot {
            owner: self,
            index: round::raw::Entry::try_index::<false>(self, index)?,
        })
    }

    pub fn slot(
        source: depot::raw::Proof<(&Self, links::Index), capacity::Physical>,
    ) -> Slot<'_, T, G, N> {
        let (owner, index) = source.into_inner();
        Slot { owner, index }
    }

    pub fn try_lane(&self, index: usize) -> Result<Lane<'_, T, G, N>, round::Bounds> {
        let index = round::raw::Entry::try_index::<true>(self, index).map_err(
            |indexed::Bounds { index, capacity }| round::Bounds::Lane { index, capacity },
        )?;
        Ok(Lane { owner: self, index })
    }

    pub fn try_head(
        &mut self,
        lane: usize,
    ) -> Result<Option<round::raw::Head<'_, T, G, N>>, round::Bounds> {
        Ok(round::raw::Head::front(&self.try_lane(lane)?))
    }

    /// Retains the group's current turn. Popping it advances to the next active lane.
    pub fn active<const GROUP: usize>(&mut self) -> Option<round::raw::Head<'_, T, G, N, true>> {
        round::raw::Head::active::<GROUP>(self)
    }

    pub fn lane<const MAX: u32>(&self, index: bounded::raw::U32<0, MAX>) -> Lane<'_, T, G, N> {
        const { assert!((MAX as usize) < N, "lane") };
        Lane {
            owner: self,
            index: index.into(),
        }
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Slot<'a, T, G, N> {
    pub const fn index(&self) -> links::Index {
        self.index
    }

    pub fn get(&self) -> Option<T> {
        round::raw::Entry::cell::<false>(self).get()
    }

    pub fn write(&self, value: T) {
        round::raw::Entry::cell::<true>(self).set(Some(value));
    }

    pub fn take(&self) -> Option<T> {
        round::raw::Entry::cell::<true>(self).take()
    }

    pub fn try_lane(&self, index: usize) -> Result<Snapshot<'a, T, G, N>, round::Bounds> {
        Ok(self.place(self.owner.try_lane(index)?.index))
    }

    pub fn lane<const MAX: u32>(&self, index: bounded::raw::U32<0, MAX>) -> Snapshot<'a, T, G, N> {
        self.place(self.owner.lane(index).index)
    }

    fn place(&self, lane: links::Index) -> Snapshot<'a, T, G, N> {
        Snapshot {
            owner: self.owner,
            position: round::Position {
                lane,
                index: self.index,
            },
        }
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Snapshot<'a, T, G, N> {
    pub fn slot(&self) -> Slot<'a, T, G, N> {
        Slot {
            owner: self.owner,
            index: self.position.index,
        }
    }

    pub fn insert(source: depot::raw::Proof<&Self, index::Initialized<Values<T, G, N>>>) {
        round::raw::Entry::initialized(source).append::<false>();
    }

    pub fn push(&self, value: T) {
        round::raw::Entry::written(self, value).append::<true>();
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Lane<'a, T, G, N> {
    pub fn front(&self) -> Option<T> {
        Some(round::raw::Head::front(self)?.get())
    }

    pub fn pop_front(&self) -> Option<T> {
        Some(round::raw::Head::front(self)?.pop())
    }
}

const _: () = {
    assert!(mem::size_of::<depot::raw::Node<links::raw::Chain>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Cell<links::Index>>() == mem::size_of::<u32>());
    assert!(mem::size_of::<Slot<'_, (), 1>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Snapshot<'_, (), 1>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Snapshot<'_, (), 1>>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Lane<'_, (), 1>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Lane<'_, (), 1>>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<round::raw::Head<'_, (), 1>>() == 2 * mem::size_of::<usize>());
};
