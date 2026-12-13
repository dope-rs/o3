use std::{convert::Infallible, num::NonZero};

use crate::{
    alloc,
    depot::{
        self,
        arena::slab::{
            self, entries,
            key::{self, cycle},
        },
        index::Initialized,
        map::{
            Plan,
            keyed::pool::{
                Allot, Gone, Handled, Listed, Live, Lodging, Park, Planned, Pool, Room, Sight,
                Steady,
            },
        },
        queue::links,
    },
};

pub struct Slab<
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    const RECYCLE: bool = false,
    L = Infallible,
> where
    L: Copy + Eq,
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    rows: Rows<T, Tag, MAX, RECYCLE, L>,
}

type Rows<T, Tag, const MAX: u32, const RECYCLE: bool, L> =
    slab::Store<T, Tag, MAX, 1, entries::Exclusive<RECYCLE, L>>;

type Proven<O, P> = depot::raw::Proof<(O, links::Index), Initialized<Live<P>>>;

impl<T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq> Planned
    for Slab<T, Tag, MAX, RECYCLE, L>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: slab::Store::try_new(plan.capacity())?,
        })
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq> Slab<T, Tag, MAX, RECYCLE, L>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    pub const fn rows(&self) -> &Rows<T, Tag, MAX, RECYCLE, L> {
        &self.rows
    }

    fn proven<O>(owner: O, slot: Live<Self>) -> Proven<O, Self> {
        unsafe { depot::raw::Proof::initialized((owner, links::Index::from(slot.slot()))) }
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq> Handled
    for Slab<T, Tag, MAX, RECYCLE, L>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    type Handle = key::Handle<Tag, MAX>;

    fn slot(key: key::Handle<Tag, MAX>) -> Option<NonZero<u32>> {
        Some(links::Index::decode(key.index())?.position())
    }

    fn key(&self, slot: Live<Self>) -> key::Handle<Tag, MAX> {
        let at = slab::raw::Position::from(Self::proven(&self.rows, slot));
        key::Handle::new(at.index().raw(), at.generation())
    }

    fn exact(&self, key: key::Handle<Tag, MAX>) -> Option<Listed<Self>> {
        Some(Listed::new(key.exact(&self.rows)?.position()))
    }

    fn found(&self, key: key::Handle<Tag, MAX>) -> Option<Sight<Self>> {
        let (at, mark) = key.lodged(&self.rows)?;
        Some(Sight {
            live: Live::new(at.position()),
            mark,
        })
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq> Allot
    for Slab<T, Tag, MAX, RECYCLE, L>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    fn room(&self) -> Option<NonZero<u32>> {
        Some(self.rows.next()?.position())
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq> Pool
    for Slab<T, Tag, MAX, RECYCLE, L>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    type Record = T;
    type Mark = L;

    fn limit(&self) -> usize {
        self.rows.capacity()
    }

    fn fill(room: Room<'_, Self>, record: T) {
        let (owner, slot) = room.into_parts();
        let next = links::Index::from(slot);
        unsafe { slab::raw::Vacant::from_next(&mut owner.rows, next) }.insert(record);
    }

    fn live(&self, slot: Live<Self>) -> &T {
        slab::raw::Position::from(Self::proven(&self.rows, slot)).read()
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut T {
        slab::raw::Occupied::from_live(Self::proven(&mut self.rows, slot)).into_mut()
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        Gone {
            record: slab::raw::Occupied::from_live(Self::proven(&mut self.rows, slot)).remove(),
            moved: None,
        }
    }

    fn shed(&mut self, slot: Live<Self>) -> Option<NonZero<u32>> {
        slab::raw::Occupied::from_live(Self::proven(&mut self.rows, slot)).discard();
        None
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging<L> {
        match self.rows.lodged(links::Index::from(slot).raw()) {
            Some(slab::Lodged::Occupied(_)) => Lodging::Listed,
            Some(slab::Lodged::Parked(_, mark)) => Lodging::Parked(mark),
            None => Lodging::Absent,
        }
    }

    fn listed(&self, slot: NonZero<u32>) -> Option<Listed<Self>> {
        self.rows.value_at(links::Index::from(slot).raw())?;
        Some(Listed::new(slot))
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq> Steady
    for Slab<T, Tag, MAX, RECYCLE, L>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, L: Copy + Eq> Park
    for Slab<T, Tag, MAX, RECYCLE, L>
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    fn mark(&self, slot: Live<Self>) -> Option<L> {
        slab::raw::Position::from(Self::proven(&self.rows, slot)).mark()
    }

    fn park(&mut self, slot: Live<Self>, mark: L) {
        slab::raw::Occupied::from_live(Self::proven(&mut self.rows, slot)).park(mark);
    }

    fn list(&mut self, slot: Live<Self>) {
        slab::raw::Parked::from_live(Self::proven(&mut self.rows, slot)).list();
    }

    fn set(&mut self, slot: Live<Self>, mark: L) {
        slab::raw::Parked::from_live(Self::proven(&mut self.rows, slot)).set(mark);
    }
}
