use std::{marker::PhantomData, num::NonZero};

use crate::{
    base::cell::region,
    depot::{
        self,
        index::Initialized,
        map::keyed::{
            Cell, Cells, Homes, Store,
            linked::{Link, Seat, Seats, link::Rows},
            pool::{Handled, Live, Pool, Split, Steady},
            sealed::cells::Spot,
        },
    },
};

pub struct Occupied<'a, P: Pool, S, B = (), const M: usize = 0> {
    pub(in crate::depot::map::keyed) pool: &'a mut P,
    pub(in crate::depot::map::keyed::linked) held: Spot<'a, Link, Link>,
    pub(in crate::depot::map::keyed::linked) rest: &'a mut [Cells<S>; M],
    pub(in crate::depot::map::keyed::linked) brand: PhantomData<B>,
}

impl<'a, P: Pool, S, B, const M: usize> Occupied<'a, P, S, B, M> {
    pub fn slot(&self) -> NonZero<u32> {
        self.held.get().slot
    }

    pub fn get(&self) -> &P::Record {
        self.pool.live(Live::new(self.held.get().slot))
    }

    pub fn get_mut(&mut self) -> &mut P::Record {
        self.pool.live_mut(Live::new(self.held.get().slot))
    }

    pub fn detach(self) -> &'a mut P::Record {
        self.pool.live_mut(Live::new(self.held.get().slot))
    }

    pub fn pool(&self) -> &P {
        self.pool
    }

    pub fn project<X>(
        live: depot::raw::Proof<(&Self, NonZero<u32>), Initialized<X>>,
    ) -> &P::Record {
        let (owner, slot) = live.into_inner();
        owner.pool.live(Live::new(slot))
    }
}

impl<P: Split, S, B, const M: usize> Occupied<'_, P, S, B, M> {
    pub fn split(&mut self) -> (&mut P::Record, P::Side<'_>) {
        self.pool.split(Live::new(self.held.get().slot))
    }
}

impl<P: Handled, S, B, const M: usize> Occupied<'_, P, S, B, M> {
    pub fn key(&self) -> P::Handle {
        self.pool.key(Live::new(self.held.get().slot))
    }
}

impl<'a, P: Pool, S: Store<Option<Link>>, const M: usize> Occupied<'a, P, S, (), M>
where
    P::Record: Cell + Homes<M>,
{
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

impl<P: Steady, S, B: region::Brand, const M: usize> Occupied<'_, P, S, B, M>
where
    P::Record: AsMut<Seats>,
{
    pub fn seat(&mut self, limit: NonZero<u32>) -> Option<Seat<B>> {
        let slot = self.held.get().slot;
        let seats = self.pool.live_mut(Live::new(slot)).as_mut();
        if seats.0 < limit.get() {
            seats.0 += 1;
            Some(Seat {
                slot,
                brand: PhantomData,
            })
        } else {
            None
        }
    }
}
