use std::{marker::PhantomData, num::NonZero};

pub use link::Link;
use link::Rows;
pub use occupied::Occupied;
pub use plot::Plot;
pub use spare::Spare;
pub use stay::Stay;
pub use vacant::Vacant;
use vacant::gap::Gap;

use crate::{
    alloc,
    base::{cell::region, marker::ThreadBound},
    depot::capacity::Full,
    depot::map::{
        Entry,
        keyed::{
            Cell, Cells, Dense, Homes, Probe, Sealed, Store, Uneven,
            pool::{Allot, Cut, Evict, Held, Listed, Live, Owner, Park, Planned, Pool, Steady},
            sealed::cells::{Test, walk},
        },
    },
};

mod link;
mod occupied;
mod plot;
mod spare;
mod stay;
mod vacant;

pub struct Table<P: Pool, S, B = (), const M: usize = 0> {
    pub(in crate::depot::map::keyed) pool: P,
    pub(in crate::depot::map::keyed) first: Cells<S>,
    pub(in crate::depot::map::keyed) rest: [Cells<S>; M],
    pub(in crate::depot::map::keyed) brand: PhantomData<(B, ThreadBound)>,
}

pub struct Seat<B> {
    pub(in crate::depot::map::keyed::linked) slot: NonZero<u32>,
    pub(in crate::depot::map::keyed::linked) brand: PhantomData<B>,
}

pub trait Plane<S, const I: usize>: Sealed {
    fn plane<'a>(&'a self, first: &'a Cells<S>) -> &'a Cells<S>;
}

type Found<'a, P, S, Q, B, const M: usize> =
    Entry<Occupied<'a, P, S, B, M>, Vacant<'a, P, S, Q, B, M>>;

struct ByLink<'r, P, Q, const I: usize> {
    pool: &'r P,
    key: Q,
    hash: u32,
}

pub trait Planes<S: Plot>: Sealed + Sized {
    fn try_new(plan: S::Plan) -> Result<Self, alloc::Error>;
}

impl<S: Plot> Planes<S> for [Cells<S>; 0] {
    fn try_new(_: S::Plan) -> Result<Self, alloc::Error> {
        Ok([])
    }
}

impl<S: Plot> Planes<S> for [Cells<S>; 1] {
    fn try_new(plan: S::Plan) -> Result<Self, alloc::Error> {
        Ok([S::try_cells(plan)?])
    }
}

impl<S, const M: usize> Plane<S, 0> for [Cells<S>; M] {
    fn plane<'a>(&'a self, first: &'a Cells<S>) -> &'a Cells<S> {
        first
    }
}

impl<S> Plane<S, 1> for [Cells<S>; 1] {
    fn plane<'a>(&'a self, _: &'a Cells<S>) -> &'a Cells<S> {
        let [cells] = self;
        cells
    }
}

impl<'r, P: Pool, Q: Probe<P::Record, I>, const I: usize> ByLink<'r, P, Q, I> {
    fn new(pool: &'r P, key: Q) -> Self {
        Self {
            pool,
            key,
            hash: key.hash() as u32,
        }
    }

    fn find<S: Store<Option<Link>>>(&self, cells: &Cells<S>) -> Option<&'r P::Record> {
        match walk(cells.thin(), self) {
            Entry::Occupied((_, record)) => Some(record),
            Entry::Vacant(_) => None,
        }
    }
}

impl<'r, P: Pool, Q: Probe<P::Record, I>, const I: usize> Test<Link> for ByLink<'r, P, Q, I> {
    type Hit = &'r P::Record;

    fn home(&self) -> u64 {
        u64::from(self.hash)
    }

    fn test(&self, cell: &Link) -> Option<&'r P::Record> {
        if cell.hash == self.hash {
            self.key.same(self.pool.live(Live::new(cell.slot)))
        } else {
            None
        }
    }
}

impl<P: Pool, S: Store<Option<Link>>, B, const M: usize> Table<P, S, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn get<Q: Probe<P::Record, I>, const I: usize>(&self, key: Q) -> Option<&P::Record>
    where
        [Cells<S>; M]: Plane<S, I>,
    {
        ByLink::<_, _, I>::new(&self.pool, key).find(self.rest.plane(&self.first))
    }

    pub fn occupied<Q: Probe<P::Record>>(&mut self, key: Q) -> Option<Occupied<'_, P, S, B, M>> {
        match Gap::seek(self, key) {
            Entry::Occupied(found) => Some(found),
            Entry::Vacant(_) => None,
        }
    }

    pub fn entry<Q: Probe<P::Record>>(&mut self, key: Q) -> Result<Found<'_, P, S, Q, B, M>, Full>
    where
        P: Allot,
    {
        match Gap::seek(self, key) {
            Entry::Occupied(found) => Ok(Entry::Occupied(found)),
            Entry::Vacant(gap) => {
                let slot = gap.pool.room().ok_or(Full)?;
                Ok(Entry::Vacant(Vacant {
                    gap: gap.at(slot),
                    key,
                }))
            }
        }
    }

    pub fn spare(&mut self) -> Option<Spare<'_, P, S, B, M>>
    where
        P: Allot,
    {
        let slot = self.pool.room()?;
        Some(Spare { table: self, slot })
    }

    pub fn find<Q: Probe<P::Record>>(&mut self, key: Q) -> Option<Held<'_, Self>> {
        let slot = self.occupied(key)?.slot();
        Some(Held::of(self, slot))
    }

    fn rows(&mut self) -> (&mut P, Rows<'_, S, M>) {
        let rows = Rows {
            first: self.first.wide(),
            rest: &mut self.rest,
        };
        (&mut self.pool, rows)
    }
}

impl<P: Pool, S: Store<Option<Link>>, B, const M: usize> Owner for Table<P, S, B, M>
where
    P::Record: Cell + Homes<M>,
{
    type Pool = P;

    fn pool(&self) -> &P {
        &self.pool
    }
}

impl<P: Pool, S: Store<Option<Link>>, const M: usize> Evict for Table<P, S, (), M> where
    P::Record: Cell + Homes<M>
{
}

impl<P: Pool, S: Store<Option<Link>>, const M: usize> Cut for Table<P, S, (), M>
where
    P::Record: Cell + Homes<M>,
{
    fn pool_mut(&mut self) -> &mut P {
        &mut self.pool
    }

    fn cut(&mut self, slot: Listed<P>) {
        let (pool, mut rows) = self.rows();
        rows.cut(pool.live(slot.live()), &slot);
    }

    fn take(&mut self, slot: Live<P>) -> P::Record {
        let (pool, rows) = self.rows();
        rows.settle(pool, slot.slot())
    }

    fn shed(&mut self, slot: Live<P>) {
        let (pool, rows) = self.rows();
        rows.shed(pool, slot.slot());
    }
}

impl<P: Pool, S: Store<Option<Link>>, const M: usize> Table<P, S, (), M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn with(pool: P, first: Cells<S>, rest: [Cells<S>; M]) -> Result<Self, Uneven> {
        let limit = pool.limit();
        if first.count() <= limit || rest.iter().any(|cells| cells.count() <= limit) {
            return Err(Uneven);
        }
        Ok(Self {
            pool,
            first,
            rest,
            brand: PhantomData,
        })
    }
}

impl<T, S: Store<Option<Link>>, const M: usize> Table<Dense<T>, S, (), M> {
    pub fn clear(&mut self) {
        self.pool.clear();
        self.first.clear();
        for cells in &mut self.rest {
            cells.clear();
        }
    }
}

impl<P: Planned, S: Plot, const M: usize> Table<P, S, (), M>
where
    P::Record: Cell + Homes<M>,
    [Cells<S>; M]: Planes<S>,
{
    pub fn try_new(plan: S::Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            pool: P::try_new(S::plan(plan))?,
            first: S::try_cells(plan)?,
            rest: Planes::try_new(plan)?,
            brand: PhantomData,
        })
    }
}

impl<P: Steady, S: Store<Option<Link>>, const M: usize> Table<P, S, (), M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn brand<'id, const ID: u8, X>(
        self,
        _: region::Token<region::Identity<'id, ID, X>>,
    ) -> Table<P, S, region::Identity<'id, ID, X>, M> {
        Table {
            pool: self.pool,
            first: self.first,
            rest: self.rest,
            brand: PhantomData,
        }
    }
}

impl<P: Steady, S: Store<Option<Link>>, B: region::Sealed, const M: usize> Table<P, S, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn seated(&mut self, seat: &Seat<B>) -> &mut P::Record {
        self.pool.live_mut(Live::new(seat.slot))
    }

    pub fn seats(&mut self, seat: &Seat<B>) -> u32 {
        let (pool, mut rows) = self.rows();
        let listed = Listed::new(seat.slot);
        rows.locate(pool.live(listed.live()), &listed)
            .as_ref()
            .seats
    }

    pub fn leave(&mut self, seat: Seat<B>) -> Option<P::Record> {
        let (pool, mut rows) = self.rows();
        let listed = Listed::new(seat.slot);
        let record = pool.live(listed.live());
        let mut first = rows.locate(record, &listed);
        let link = first.get_mut();
        if link.seats > 1 {
            link.seats -= 1;
            return None;
        }
        first.close();
        rows.cut_rest(record, &listed);
        Some(rows.settle(pool, seat.slot))
    }
}

impl<'a, P: Park, S: Store<Option<Link>>, const M: usize> Held<'a, Table<P, S, (), M>, false>
where
    P::Record: Cell + Homes<M>,
{
    pub fn link(self) -> Occupied<'a, P, S, (), M> {
        self.owner.pool.list(Live::new(self.slot));
        Occupied::bind(self.owner, Live::new(self.slot))
    }

    pub fn entry<Q: Probe<P::Record>>(
        self,
        key: Q,
    ) -> Entry<Occupied<'a, P, S, (), M>, Stay<'a, P, S, M>> {
        match Gap::seek(self.owner, key) {
            Entry::Occupied(found) => Entry::Occupied(found),
            Entry::Vacant(gap) => Entry::Vacant(Stay(gap.at(self.slot))),
        }
    }
}
