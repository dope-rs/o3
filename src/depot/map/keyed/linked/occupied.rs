use std::{marker::PhantomData, num::NonZero};

use crate::{
    base::cell::region,
    depot::map::keyed::{
        Cell, Cells, Homes, Store,
        linked::{Link, Seat, Table, link::Rows},
        pool::{Handled, Live, Pool, Split, Steady},
        sealed::cells::Spot,
    },
};

pub struct Occupied<'a, P: Pool, S, B = (), const M: usize = 0> {
    pub(in crate::depot::map::keyed) pool: &'a mut P,
    held: Spot<'a, Link, Link>,
    rest: &'a mut [Cells<S>; M],
    brand: PhantomData<B>,
}

impl<'a, P: Pool, S, B, const M: usize> Occupied<'a, P, S, B, M> {
    pub(super) fn new(
        pool: &'a mut P,
        held: Spot<'a, Link, Link>,
        rest: &'a mut [Cells<S>; M],
    ) -> Self {
        Self {
            pool,
            held,
            rest,
            brand: PhantomData,
        }
    }

    pub fn slot(&self) -> NonZero<u32> {
        self.held.as_ref().slot
    }

    pub fn get(&self) -> &P::Record {
        self.pool.live(Live::new(self.slot()))
    }

    pub fn get_mut(&mut self) -> &mut P::Record {
        self.pool.live_mut(Live::new(self.slot()))
    }

    pub fn detach(self) -> &'a mut P::Record {
        self.pool.live_mut(Live::new(self.slot()))
    }

    pub fn pool(&self) -> &P {
        self.pool
    }
}

impl<P: Split, S, B, const M: usize> Occupied<'_, P, S, B, M> {
    pub fn split(&mut self) -> (&mut P::Record, P::Side<'_>) {
        self.pool.split(Live::new(self.slot()))
    }
}

impl<P: Handled, S, B, const M: usize> Occupied<'_, P, S, B, M> {
    pub fn key(&self) -> P::Handle {
        self.pool.key(Live::new(self.slot()))
    }
}

impl<'a, P: Pool, S: Store<Option<Link>>, const M: usize> Occupied<'a, P, S, (), M>
where
    P::Record: Cell + Homes<M>,
{
    pub(in crate::depot::map::keyed) fn bind(
        table: &'a mut Table<P, S, (), M>,
        live: Live<P>,
    ) -> Self {
        let slot = live.slot();
        let record = table.pool.live(live);
        let link = Link::new(record.home(), slot);
        Link::bind_rest(&mut table.rest, record, slot);
        let held = table.first.wide().bind(link);
        Self::new(&mut table.pool, held, &mut table.rest)
    }

    fn lift(self) -> (&'a mut P, Rows<'a, S, M>, NonZero<u32>) {
        let (link, first) = self.held.close();
        let mut rows = Rows {
            first,
            rest: self.rest,
        };
        rows.cut_rest::<P>(self.pool.live(Live::new(link.slot)), &link.listed());
        (self.pool, rows, link.slot)
    }

    pub fn into_inner(self) -> P::Record {
        let (pool, rows, slot) = self.lift();
        rows.settle(pool, slot)
    }

    pub fn discard(self) {
        let (pool, rows, slot) = self.lift();
        rows.shed(pool, slot);
    }
}

impl<P: Steady, S: Store<Option<Link>>, B: region::Sealed, const M: usize> Occupied<'_, P, S, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn seat(&mut self, limit: NonZero<u32>) -> Option<Seat<B>> {
        let link = self.held.get_mut();
        if link.seats >= limit.get() {
            return None;
        }
        link.seats += 1;
        Some(Seat {
            slot: link.slot,
            brand: PhantomData,
        })
    }
}
