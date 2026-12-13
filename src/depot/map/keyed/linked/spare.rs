use std::num::NonZero;

use crate::depot::{
    self,
    index::Vacant,
    map::{
        Entry,
        keyed::{
            Cell, Dense, Homes, Probe, Store,
            linked::{self, Found, Gap, Link, Table},
            pool::{Held, Live, Park, Pool, Room},
        },
    },
};

pub struct Spare<'a, P: Pool, S, B = (), const M: usize = 0> {
    pub(in crate::depot::map::keyed::linked) table: &'a mut Table<P, S, B, M>,
    pub(in crate::depot::map::keyed::linked) slot: NonZero<u32>,
}

type Open<'a, P, S, B, const M: usize> =
    depot::raw::Proof<(&'a mut Table<P, S, B, M>, NonZero<u32>), Vacant<P>>;

impl<'a, P: Pool, S: Store<Option<Link>>, B, const M: usize> Spare<'a, P, S, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn from_room(open: Open<'a, P, S, B, M>) -> Self {
        let (table, slot) = open.into_inner();
        Self { table, slot }
    }

    pub fn slot(&self) -> NonZero<u32> {
        self.slot
    }

    pub fn push(self, record: P::Record) -> NonZero<u32> {
        let slot = self.slot;
        self.table.first.wide().bind(Link::new(record.home(), slot));
        Link::bind_rest(&mut self.table.rest, &record, slot);
        P::fill(Room::new(&mut self.table.pool, slot), record);
        slot
    }

    pub fn entry<Q: Probe<P::Record>>(self, key: Q) -> Found<'a, P, S, Q, B, M> {
        match Gap::seek(self.table, key) {
            Entry::Occupied(found) => Entry::Occupied(found),
            Entry::Vacant(gap) => Entry::Vacant(linked::Vacant {
                gap: gap.at(self.slot),
                key,
            }),
        }
    }
}

impl<'a, P: Park, S: Store<Option<Link>>, const M: usize> Spare<'a, P, S, (), M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn park(self, record: P::Record, mark: P::Mark) -> Held<'a, Table<P, S, (), M>, false> {
        let slot = self.slot;
        P::fill(Room::new(&mut self.table.pool, slot), record);
        self.table.pool.park(Live::new(slot), mark);
        Held::of(self.table, slot)
    }
}

const _: () = {
    type Plain = Table<Dense<Link>, Box<[Option<Link>]>>;
    assert!(size_of::<Spare<'_, Dense<Link>, Box<[Option<Link>]>>>() == 2 * size_of::<&Plain>());
};
