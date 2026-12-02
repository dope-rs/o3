//! Copy payloads whose initialization and lane membership have one owner.

use std::{cell::Cell, marker::PhantomData, mem, num::NonZero};

use crate::{
    alloc,
    base::num::bounded,
    depot::{
        self, capacity, index,
        queue::{indexed::shared, links, resident, round, round::phase},
    },
};

type Capacity<T> = resident::Capacity<Cell<Option<T>>, (), Cell<links::Index>>;
type Block<T> =
    alloc::raw::Block<Capacity<T>, (), alloc::raw::Initialized, depot::raw::Node<Cell<Option<T>>>>;

/// Closed ownership of resident payloads and insertion-ordered fair lanes.
pub struct Values<T: Copy, const G: usize, const N: usize = 0> {
    block: Block<T>,
    groups: [links::Cycle; G],
}

/// One resident admitted by the owner that controls its initialization.
pub struct Slot<'a, T: Copy, const G: usize, const N: usize = 0> {
    owner: &'a Values<T, G, N>,
    index: links::Index,
}

/// One lane admitted against its original owner's extent.
pub struct Lane<'a, T: Copy, const G: usize, const N: usize = 0> {
    owner: &'a Values<T, G, N>,
    index: links::Index,
}

/// One fair group belonging to its original owner.
pub struct Group<'a, T: Copy, const G: usize, const N: usize = 0> {
    owner: &'a Values<T, G, N>,
    index: usize,
}

/// One initialized front retained through its callback-free consumption.
pub struct Head<'a, T: Copy, const G: usize, const N: usize = 0, const ACTIVE: bool = false> {
    owner: &'a Values<T, G, N>,
    position: round::Position,
}

/// An admitted resident and lane whose membership may change before use.
pub struct Snapshot<'a, T: Copy, const G: usize, P, const N: usize = 0> {
    owner: &'a Values<T, G, N>,
    position: round::Position,
    phase: PhantomData<P>,
}

#[derive(Debug)]
pub struct Front;

#[derive(Debug)]
pub struct Place;

#[derive(Debug)]
pub struct Turn;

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
        let block = alloc::raw::Uninit::try_planes(
            extent,
            (),
            |index| {
                // SAFETY: the admitted extent bounds both initialized planes.
                let key = unsafe { links::Index::new_usize(index) };
                (
                    depot::raw::Node::vacant(Cell::new(None), key.raw(), links::Index::END),
                    Cell::new(unsafe { links::Index::new_usize(0) }),
                )
            },
            |index| depot::raw::Node::vacant(links::raw::Chain::new(), index as u32, links::Index::END),
        )?;
        Ok(Self {
            block,
            groups: [const { links::Cycle::new() }; G],
        })
    }
}

impl<T: Copy, const G: usize, const N: usize> Values<T, G, N> {
    pub fn try_fixed(capacity: usize) -> Result<Self, alloc::Error> {
        const { assert!(N != 0 && N <= u32::MAX as usize, "lanes") };
        let Values { block, groups } =
            Values::<T, G>::try_new(capacity, NonZero::<usize>::MIN.saturating_add(N - 1))?;
        Ok(Self { block, groups })
    }

    pub fn try_slot(&self, index: usize) -> Result<Slot<'_, T, G, N>, shared::Bounds> {
        let capacity = self.block.as_ref().len();
        if index >= capacity {
            return Err(shared::Bounds { index, capacity });
        }
        Ok(Slot {
            owner: self,
            // SAFETY: the original extent admitted this resident.
            index: unsafe { links::Index::new_usize(index) },
        })
    }

    pub fn slot(
        source: depot::raw::Proof<(&Self, links::Index), capacity::Physical>,
    ) -> Slot<'_, T, G, N> {
        let (owner, index) = source.into_inner();
        Slot { owner, index }
    }

    pub fn try_lane(&self, index: usize) -> Result<Lane<'_, T, G, N>, round::Bounds> {
        let capacity = self.block.tail().len();
        if index >= capacity {
            return Err(round::Bounds::Lane { index, capacity });
        }
        Ok(Lane {
            owner: self,
            // SAFETY: the original extent admitted this lane.
            index: unsafe { links::Index::new_usize(index) },
        })
    }

    pub fn lane<const MAX: u32>(&self, index: bounded::raw::U32<0, MAX>) -> Lane<'_, T, G, N> {
        const { assert!((MAX as usize) < N, "lane") };
        Lane {
            owner: self,
            // SAFETY: the static lane extent bounds this original index.
            index: unsafe { links::Index::new_usize(index.into_usize()) },
        }
    }

    pub fn group<const I: usize>(&self) -> Group<'_, T, G, N> {
        const { assert!(I < G, "round group index exceeds the group count") };
        Group {
            owner: self,
            index: I,
        }
    }

    pub fn has_pending(&self) -> bool {
        self.groups.iter().any(|ring| !ring.is_empty())
    }

    /// # Safety
    /// The index belongs to this owner's admitted lane extent.
    unsafe fn join(
        &self,
        index: links::Index,
    ) -> round::Join<'_, [depot::raw::Node<Cell<Option<T>>>], [depot::raw::Node<links::raw::Chain>]>
    {
        let lanes = self.block.tail();
        round::Join {
            hooks: self.block.as_ref(),
            lanes,
            entries: unsafe { lanes.get_unchecked(index.get()) },
            active: &self.groups[index.get() % G],
            index,
        }
    }

    /// # Safety
    /// The position and current membership belong to this unchanged owner.
    unsafe fn push_from(&self, position: round::Position, lane: Option<links::Index>) {
        let index = position.index;
        let vacant = if let Some(lane) = lane {
            round::Join::remove(unsafe { depot::raw::Proof::new((self.join(lane), index)) })
        } else {
            unsafe {
                links::Detached::new(
                    depot::raw::Hooks::hook_raw(self.block.as_ref(), index),
                    index,
                )
            }
        };
        let target = unsafe { self.join(position.lane) };
        // SAFETY: the detached resident and destination retain the same owner.
        round::Join::push(unsafe { depot::raw::Proof::new((target, vacant)) });
        unsafe { self.block.values().get_unchecked(index.get()) }.set(position.lane);
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Slot<'a, T, G, N> {
    pub const fn index(&self) -> links::Index {
        self.index
    }

    fn cell(&self) -> &'a Cell<Option<T>> {
        // SAFETY: this index retains its original initialized resident cell.
        unsafe { self.owner.block.as_ref().get_unchecked(self.index.get()) }
    }

    fn linked_lane(&self) -> Option<links::Index> {
        let node = unsafe { self.owner.block.as_ref().get_unchecked(self.index.get()) };
        self.index.is_linked(node.hook()).then(|| {
            // SAFETY: live membership retains a lane admitted against this same owner.
            unsafe { self.owner.block.values().get_unchecked(self.index.get()) }.get()
        })
    }

    fn clear(&self) -> &'a Cell<Option<T>> {
        if let Some(lane) = self.linked_lane() {
            // SAFETY: this retained slot owns the exact current membership.
            round::Join::remove(unsafe {
                depot::raw::Proof::new((self.owner.join(lane), self.index))
            })
            .idle();
        }
        self.cell()
    }

    pub fn get(&self) -> Option<T> {
        self.cell().get()
    }

    pub fn write(&self, value: T) {
        self.clear().set(Some(value));
    }

    pub fn take(&self) -> Option<T> {
        self.clear().take()
    }

    pub fn try_lane(&self, index: usize) -> Result<Snapshot<'a, T, G, Place, N>, round::Bounds> {
        let lane = self.owner.try_lane(index)?;
        Ok(Snapshot::new(
            self.owner,
            round::Position {
                lane: lane.index,
                index: self.index,
            },
        ))
    }

    pub fn lane<const MAX: u32>(
        &self,
        index: bounded::raw::U32<0, MAX>,
    ) -> Snapshot<'a, T, G, Place, N> {
        let lane = self.owner.lane(index);
        Snapshot::new(
            self.owner,
            round::Position {
                lane: lane.index,
                index: self.index,
            },
        )
    }
}

impl<'a, T: Copy, const G: usize, P, const N: usize> Snapshot<'a, T, G, P, N> {
    fn new(owner: &'a Values<T, G, N>, position: round::Position) -> Self {
        Self {
            owner,
            position,
            phase: PhantomData,
        }
    }

    fn resolve<const FAIR: bool>(&self) -> Option<Head<'a, T, G, N, FAIR>> {
        // SAFETY: this snapshot retains admission of its lane to this owner.
        let lane = unsafe { self.owner.join(self.position.lane) };
        if lane.entries.first() != Some(self.position.index) {
            return None;
        }
        let head = Head {
            owner: self.owner,
            position: self.position,
        };
        // SAFETY: the live FIFO front retains its nonempty active lane.
        (!FAIR || unsafe { lane.active.first_live() } == self.position.lane).then_some(head)
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Snapshot<'a, T, G, Place, N> {
    pub fn slot(&self) -> Slot<'a, T, G, N> {
        Slot {
            owner: self.owner,
            index: self.position.index,
        }
    }

    pub fn insert(source: depot::raw::Proof<&Self, index::Initialized<Values<T, G, N>>>) {
        let place = source.into_inner();
        let lane = place.slot().linked_lane();
        if lane == Some(place.position.lane) {
            return;
        }
        // SAFETY: the same initialized resident and current membership are retained.
        unsafe { place.owner.push_from(place.position, lane) };
    }

    pub fn push(&self, value: T) {
        let slot = self.slot();
        slot.cell().set(Some(value));
        let lane = slot.linked_lane();
        // SAFETY: the destination and newly initialized resident share this owner.
        unsafe { self.owner.push_from(self.position, lane) };
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Lane<'a, T, G, N> {
    fn head(&self) -> Option<Head<'a, T, G, N>> {
        // SAFETY: this lane retains the original extent that admitted its index.
        let track = unsafe { self.owner.block.tail().get_unchecked(self.index.get()) };
        let index = track.first()?;
        Some(Head {
            owner: self.owner,
            position: round::Position {
                lane: self.index,
                index,
            },
        })
    }

    pub fn front(&self) -> Option<(Snapshot<'a, T, G, Front, N>, T)> {
        let head = self.head()?;
        Some((Snapshot::new(head.owner, head.position), head.get()))
    }

    pub fn pop_front(&self) -> Option<T> {
        Some(self.head()?.pop())
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Group<'a, T, G, N> {
    fn head(&self) -> Option<Head<'a, T, G, N, true>> {
        // SAFETY: the static group index was admitted against this owner.
        let ring = unsafe { self.owner.groups.get_unchecked(self.index) };
        let lane = ring.first()?;
        let track = unsafe { self.owner.block.tail().get_unchecked(lane.get()) };
        // SAFETY: an active lane retains a nonempty FIFO until immediate consumption.
        let index = unsafe { track.front_key() };
        Some(Head {
            owner: self.owner,
            position: round::Position { lane, index },
        })
    }

    pub fn active(&self) -> Option<(Snapshot<'a, T, G, Turn, N>, T)> {
        let head = self.head()?;
        Some((Snapshot::new(head.owner, head.position), head.get()))
    }

    pub fn next(&self) -> Option<T> {
        let head = self.head()?;
        Some(head.pop())
    }
}

impl<T: Copy, const G: usize, const N: usize, const ACTIVE: bool> Head<'_, T, G, N, ACTIVE> {
    pub const fn index(&self) -> usize {
        self.position.index.get()
    }

    pub fn get(&self) -> T {
        let value = Slot {
            owner: self.owner,
            index: self.position.index,
        }
        .get();
        // SAFETY: the closed owner's live Head retains Some without intervening reentry.
        unsafe { *crate::mem::raw::initialized(&value) }
    }

    pub fn pop(self) -> T {
        let value = self.get();
        // SAFETY: this exact Head retains its FIFO front; ACTIVE also retains
        // the active-ring front and advances its turn on partial consumption.
        unsafe {
            self.owner
                .join(self.position.lane)
                .remove_front::<ACTIVE, ACTIVE>(self.position.index)
        }
        .idle();
        Slot {
            owner: self.owner,
            index: self.position.index,
        }
        .cell()
        .set(None);
        value
    }
}

impl<T: Copy, const G: usize, const N: usize> Head<'_, T, G, N> {
    pub fn rotate(&mut self) {
        // SAFETY: Head retains this exact lane and current front.
        let lane = unsafe { self.owner.join(self.position.lane) };
        let entries = lane.entries;
        let vacant = round::Join::head::<true>(unsafe {
            depot::raw::Proof::new((round::Join { ..lane }, self.position.index))
        });
        // SAFETY: the detached resident and destination retain the same owner.
        round::Join::push(unsafe { depot::raw::Proof::new((lane, vacant)) });
        // SAFETY: reinsertion retains this lane's nonempty FIFO.
        self.position.index = unsafe { entries.front_key() };
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> depot::raw::Admit
    for depot::raw::Proof<Lane<'a, T, G, N>, phase::Ready>
{
    type Output = Option<Head<'a, T, G, N>>;

    fn admit(self) -> Self::Output {
        self.into_inner().head()
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> depot::raw::Admit
    for depot::raw::Proof<Snapshot<'a, T, G, Front, N>, phase::Ready>
{
    type Output = Option<Head<'a, T, G, N>>;

    fn admit(self) -> Self::Output {
        self.into_inner().resolve::<false>()
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> depot::raw::Admit
    for depot::raw::Proof<Snapshot<'a, T, G, Turn, N>, phase::Ready>
{
    type Output = Option<Head<'a, T, G, N, true>>;

    fn admit(self) -> Self::Output {
        self.into_inner().resolve::<true>()
    }
}

const _: () = {
    assert!(mem::size_of::<depot::raw::Node<links::raw::Chain>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Cell<links::Index>>() == mem::size_of::<u32>());
    assert!(mem::size_of::<Slot<'_, (), 1>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Snapshot<'_, (), 1, Place>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Snapshot<'_, (), 1, Place>>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Lane<'_, (), 1>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Lane<'_, (), 1>>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Head<'_, (), 1>>() == 2 * mem::size_of::<usize>());
};
