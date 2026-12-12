use std::num::NonZero;

use crate::{
    base::cell::region,
    depot::map::{
        Entry,
        keyed::{
            Bonded, Cell, Dense, Homes, Probe, Store,
            linked::{Found, Gap, Link, Table},
            pool::{Held, Live, Loose, Named, Outside, Park, Permit, Pool, Room},
        },
    },
};

pub struct Spare<'a, P: Pool, S, B = (), const M: usize = 0> {
    pub(in crate::depot::map::keyed) table: &'a mut Table<P, S, B, M>,
    pub(in crate::depot::map::keyed) room: Room<P>,
}

type Sited<'a, P, S, B, const M: usize> =
    Entry<Held<'a, Table<P, S, B, M>>, Spare<'a, P, S, B, M>>;

impl<'a, P: Pool, S: Store<Option<Link>>, B, const M: usize> Spare<'a, P, S, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn slot(&self) -> NonZero<u32> {
        self.room.slot()
    }

    pub fn push(self, record: P::Record) -> NonZero<u32> {
        let slot = self.room.slot();
        let hash = record.home() as u32;
        self.table.first.wide().bind(Link { hash, slot });
        Link::bind_rest(&mut self.table.rest, &record, slot);
        self.table.pool.fill(self.room, record);
        slot
    }

    pub fn entry<Q: Probe<P::Record>>(self, key: Q) -> Found<'a, P, S, Q, B, M> {
        match Gap::seek(self.table, key) {
            Entry::Occupied(found) => Entry::Occupied(found),
            Entry::Vacant(gap) => Entry::Vacant(gap.room(self.room)),
        }
    }
}

impl<'a, P: Named, S: Store<Option<Link>>, B, const M: usize> Spare<'a, P, S, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn at(
        table: &'a mut Table<P, S, B, M>,
        slot: NonZero<u32>,
    ) -> Result<Sited<'a, P, S, B, M>, Outside> {
        Ok(match table.pool.named(slot)? {
            Entry::Occupied(()) => Entry::Occupied(Held::of(table, slot)),
            Entry::Vacant(()) => Entry::Vacant(Self {
                table,
                room: Room::new(slot),
            }),
        })
    }
}

impl<'a, T, S, B: region::Brand, const M: usize> Spare<'a, Bonded<T, B>, S, (), M> {
    pub fn under(
        table: &'a mut Table<Bonded<T, B>, S, (), M>,
        permit: Permit<Bonded<T, B>>,
    ) -> Self {
        let room = table.pool.redeem(permit);
        Self { table, room }
    }

    pub fn reserve(self) -> Permit<Bonded<T, B>> {
        self.table.pool.grant(self.room)
    }
}

impl<'a, P: Park, S: Store<Option<Link>>, const M: usize> Spare<'a, P, S, (), M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn park(self, record: P::Record, mark: P::Mark) -> Loose<'a, Table<P, S, (), M>> {
        let slot = self.room.slot();
        self.table.pool.fill(self.room, record);
        self.table.pool.park(Live::new(slot), mark);
        Loose::of(self.table, slot)
    }
}

const _: () = {
    type Plain = Table<Dense<Link>, Box<[Option<Link>]>>;
    assert!(size_of::<Spare<'_, Dense<Link>, Box<[Option<Link>]>>>() == 2 * size_of::<&Plain>());
};
