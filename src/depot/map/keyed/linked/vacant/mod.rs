use std::{marker::PhantomData, num::NonZero};

use crate::{
    base::cell::region,
    depot::map::{
        Entry,
        keyed::{
            Cell, Cells, Homes, Key, Probe, Store,
            linked::{ByLink, Link, Occupied, Seat, Seats, Side},
            pool::{Pool, Room, Steady},
            sealed::cells::{Spot, walk},
        },
    },
};

pub(in crate::depot::map::keyed::linked) mod gap;

pub struct Vacant<'a, P: Pool, S, Q, B = (), const M: usize = 0> {
    pub(in crate::depot::map::keyed::linked) pool: &'a mut P,
    pub(in crate::depot::map::keyed::linked) room: Room<P>,
    pub(in crate::depot::map::keyed::linked) free: Spot<'a, Link, Option<Link>>,
    pub(in crate::depot::map::keyed::linked) rest: &'a mut [Cells<S>; M],
    pub(in crate::depot::map::keyed::linked) key: Q,
    pub(in crate::depot::map::keyed::linked) hash: u32,
    pub(in crate::depot::map::keyed::linked) brand: PhantomData<B>,
}

impl<'a, P: Pool, S: Store<Option<Link>>, Q: Probe<P::Record>, B, const M: usize>
    Vacant<'a, P, S, Q, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn key(&self) -> Q {
        self.key
    }

    pub fn slot(&self) -> NonZero<u32> {
        self.room.slot()
    }

    pub fn get<O: Probe<P::Record, I>, const I: usize>(&self, key: O) -> Option<&P::Record>
    where
        [Cells<S>; M]: Side<S, I>,
    {
        match walk(self.rest.side().thin(), &ByLink::new(&*self.pool, key)) {
            Entry::Occupied((_, record)) => Some(record),
            Entry::Vacant(()) => None,
        }
    }

    pub fn insert(self, rest: Q::Rest) -> Occupied<'a, P, S, B, M>
    where
        Q: Key<P::Record>,
    {
        let record = self.key.make(rest);
        self.bare().push(record)
    }
}

impl<'a, P: Pool, S: Store<Option<Link>>, Q, B, const M: usize> Vacant<'a, P, S, Q, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn bare(self) -> Vacant<'a, P, S, (), B, M> {
        Vacant {
            pool: self.pool,
            room: self.room,
            free: self.free,
            rest: self.rest,
            key: (),
            hash: self.hash,
            brand: PhantomData,
        }
    }

    pub fn push(self, record: P::Record) -> Occupied<'a, P, S, B, M> {
        let slot = self.room.slot();
        Link::bind_rest(self.rest, &record, slot);
        self.pool.fill(self.room, record);
        Occupied {
            pool: self.pool,
            held: self.free.fill(Link {
                hash: self.hash,
                slot,
            }),
            rest: self.rest,
            brand: PhantomData,
        }
    }
}

impl<P: Steady, S: Store<Option<Link>>, Q: Key<P::Record>, B: region::Brand, const M: usize>
    Vacant<'_, P, S, Q, B, M>
where
    P::Record: Cell + Homes<M> + AsMut<Seats>,
{
    pub fn seat(self, rest: Q::Rest) -> Seat<B> {
        let mut found = self.insert(rest);
        found.get_mut().as_mut().0 = 1;
        Seat {
            slot: found.slot(),
            brand: PhantomData,
        }
    }
}
