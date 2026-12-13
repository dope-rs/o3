use std::{marker::PhantomData, num::NonZero};

use crate::{
    base::cell::region,
    depot::map::keyed::{
        Cell, Homes, Key, Probe, Store,
        linked::{ByLink, Link, Occupied, Seat},
        pool::{Pool, Room, Steady},
    },
};

pub(in crate::depot::map::keyed::linked) mod gap;

pub struct Vacant<'a, P: Pool, S, Q, B = (), const M: usize = 0> {
    pub(super) gap: gap::Gap<'a, P, S, B, M>,
    pub(super) key: Q,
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
        self.gap.slot
    }

    pub fn insert(self, rest: Q::Rest) -> Occupied<'a, P, S, B, M>
    where
        Q: Key<P::Record>,
    {
        let record = self.key.make(rest);
        self.push(record)
    }
}

impl<P: Pool, S: Store<Option<Link>>, Q: Probe<P::Record>, B> Vacant<'_, P, S, Q, B, 1>
where
    P::Record: Cell + Homes<1>,
{
    pub fn get<O: Probe<P::Record, 1>>(&self, key: O) -> Option<&P::Record> {
        let [cells] = &*self.gap.rest;
        ByLink::<_, _, 1>::new(self.gap.pool, key).find(cells)
    }
}

impl<'a, P: Pool, S: Store<Option<Link>>, Q, B, const M: usize> Vacant<'a, P, S, Q, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn bare(self) -> Vacant<'a, P, S, (), B, M> {
        Vacant {
            gap: self.gap,
            key: (),
        }
    }

    pub fn push(self, record: P::Record) -> Occupied<'a, P, S, B, M> {
        self.fill(record, 0)
    }

    fn fill(self, record: P::Record, seats: u32) -> Occupied<'a, P, S, B, M> {
        let gap = self.gap;
        Link::bind_rest(gap.rest, &record, gap.slot);
        P::fill(Room::new(gap.pool, gap.slot), record);
        gap.finish(seats)
    }
}

impl<P: Steady, S: Store<Option<Link>>, Q: Key<P::Record>, B: region::Sealed, const M: usize>
    Vacant<'_, P, S, Q, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn seat(self, rest: Q::Rest) -> Seat<B> {
        let record = self.key.make(rest);
        let slot = self.gap.slot;
        self.fill(record, 1);
        Seat {
            slot,
            brand: PhantomData,
        }
    }
}
