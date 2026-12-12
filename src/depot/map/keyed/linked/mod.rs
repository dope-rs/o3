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
    depot::map::{
        Entry,
        keyed::{
            Cell, Cells, Full, Homes, Probe, Sealed, Store, Uneven,
            pool::{
                Allot, Clear, Cut, Held, Listed, Live, Loose, Owner, Park, Planned, Pool, Room,
                Steady,
            },
            sealed::cells::{Test, walk},
        },
    },
};

mod link;
mod occupied;
mod plot;
pub mod raw;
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

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Seats(pub(in crate::depot::map::keyed::linked) u32);

pub trait Side<S, const I: usize>: Sealed {
    fn side(&self) -> &Cells<S>;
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
        self.side()
    }
}

impl<S> Side<S, 1> for [Cells<S>; 1] {
    fn side(&self) -> &Cells<S> {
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
        let cells = self.rest.plane(&self.first);
        match walk(cells.thin(), &ByLink::new(&self.pool, key)) {
            Entry::Occupied((_, record)) => Some(record),
            Entry::Vacant(()) => None,
        }
    }

    pub fn occupied<Q: Probe<P::Record>>(
        &mut self,
        key: Q,
    ) -> Option<Occupied<'_, P, S, B, M>> {
        match walk(self.first.wide(), &ByLink::<_, _, 0>::new(&self.pool, key)) {
            Entry::Occupied((held, _)) => Some(Occupied {
                pool: &mut self.pool,
                held,
                rest: &mut self.rest,
                brand: PhantomData,
            }),
            Entry::Vacant(_) => None,
        }
    }

    pub fn entry<Q: Probe<P::Record>>(&mut self, key: Q) -> Result<Found<'_, P, S, Q, B, M>, Full>
    where
        P: Allot,
    {
        match Gap::seek(self, key) {
            Entry::Occupied(found) => Ok(Entry::Occupied(found)),
            Entry::Vacant(gap) => match Room::of(&*gap.pool) {
                Some(room) => Ok(Entry::Vacant(gap.room(room))),
                None => Err(Full),
            },
        }
    }

    pub fn spare(&mut self) -> Option<Spare<'_, P, S, B, M>>
    where
        P: Allot,
    {
        let room = Room::of(&self.pool)?;
        Some(Spare { table: self, room })
    }

    pub fn held(&mut self, slot: NonZero<u32>) -> Option<Held<'_, Self>> {
        let slot = self.pool.listed(slot)?.slot();
        Some(Held::of(self, slot))
    }

    pub fn find<Q: Probe<P::Record>>(&mut self, key: Q) -> Option<Held<'_, Self>> {
        let slot = self.occupied(key)?.slot();
        Some(Held::of(self, slot))
    }

    pub fn pool(&self) -> &P {
        &self.pool
    }

    fn rows(&mut self) -> (&mut P, Rows<'_, S, M>) {
        let rows = Rows {
            first: self.first.wide(),
            rest: &mut self.rest,
        };
        (&mut self.pool, rows)
    }
}

impl<P: Pool, S, B, const M: usize> Owner for Table<P, S, B, M> {
    type Pool = P;

    fn pool(&self) -> &P {
        &self.pool
    }

    fn pool_mut(&mut self) -> &mut P {
        &mut self.pool
    }
}

impl<P: Pool, S: Store<Option<Link>>, const M: usize> Cut for Table<P, S, (), M>
where
    P::Record: Cell + Homes<M>,
{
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

impl<P: Clear, S: Store<Option<Link>>, const M: usize> Table<P, S, (), M> {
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
    P::Record: Cell + Homes<M> + AsMut<Seats>,
{
    pub fn brand<B: region::Brand>(self, _: region::Token<B>) -> Table<P, S, B, M> {
        Table {
            pool: self.pool,
            first: self.first,
            rest: self.rest,
            brand: PhantomData,
        }
    }
}

impl<P: Steady, S: Store<Option<Link>>, B: region::Brand, const M: usize> Table<P, S, B, M>
where
    P::Record: Cell + Homes<M> + AsMut<Seats>,
{
    pub fn seated(&mut self, seat: &Seat<B>) -> &mut P::Record {
        self.pool.live_mut(Live::new(seat.slot))
    }

    pub fn leave(&mut self, seat: Seat<B>) -> Option<P::Record> {
        let seats = self.pool.live_mut(Live::new(seat.slot)).as_mut();
        seats.0 -= 1;
        if seats.0 == 0 {
            let (pool, rows) = self.rows();
            Some(rows.evict(pool, Listed::new(seat.slot)))
        } else {
            None
        }
    }
}

impl Seats {
    pub const fn count(self) -> u32 {
        self.0
    }
}

impl<'a, P: Pool, S: Store<Option<Link>>, const M: usize> Loose<'a, Table<P, S, (), M>>
where
    P::Record: Cell + Homes<M>,
{
    pub(in crate::depot::map::keyed) fn bind(self) -> Occupied<'a, P, S, (), M> {
        let table = self.owner;
        let record = table.pool.live(Live::new(self.slot));
        let hash = record.home() as u32;
        Link::bind_rest(&mut table.rest, record, self.slot);
        let held = table.first.wide().bind(Link {
            hash,
            slot: self.slot,
        });
        Occupied {
            pool: &mut table.pool,
            held,
            rest: &mut table.rest,
            brand: PhantomData,
        }
    }
}

impl<'a, P: Park, S: Store<Option<Link>>, const M: usize> Loose<'a, Table<P, S, (), M>>
where
    P::Record: Cell + Homes<M>,
{
    pub fn link(self) -> Occupied<'a, P, S, (), M> {
        self.owner.pool.list(Live::new(self.slot));
        self.bind()
    }

    pub fn entry<Q: Probe<P::Record>>(
        self,
        key: Q,
    ) -> Entry<Occupied<'a, P, S, (), M>, Stay<'a, P, S, M>> {
        let table = self.owner;
        let test = ByLink::<_, _, 0>::new(&table.pool, key);
        let hash = test.hash;
        match walk(table.first.wide(), &test) {
            Entry::Occupied((held, _)) => Entry::Occupied(Occupied {
                pool: &mut table.pool,
                held,
                rest: &mut table.rest,
                brand: PhantomData,
            }),
            Entry::Vacant(free) => Entry::Vacant(Stay {
                pool: &mut table.pool,
                free,
                rest: &mut table.rest,
                slot: self.slot,
                hash,
            }),
        }
    }
}
