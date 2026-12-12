use std::num::NonZero;

use crate::depot::map::keyed::{
    Cell, Cells, Homes, Store,
    pool::{Listed, Live, Pool},
    sealed::cells::{Met, Test, Wide},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Link {
    pub(in crate::depot::map::keyed::linked) hash: u32,
    pub(in crate::depot::map::keyed::linked) slot: NonZero<u32>,
}

pub(in crate::depot::map::keyed::linked) struct Rows<'a, S, const M: usize> {
    pub(in crate::depot::map::keyed::linked) first: Wide<'a, Link>,
    pub(in crate::depot::map::keyed::linked) rest: &'a mut [Cells<S>; M],
}

impl Cell for Link {
    fn home(&self) -> u64 {
        u64::from(self.hash)
    }
}

impl Test<Link> for Link {
    type Hit = Met;

    fn home(&self) -> u64 {
        u64::from(self.hash)
    }

    fn test(&self, cell: &Link) -> Option<Met> {
        if cell.slot == self.slot {
            Some(Met)
        } else {
            None
        }
    }
}

impl Link {
    pub(in crate::depot::map::keyed::linked) const fn listed<P: Pool>(self) -> Listed<P> {
        Listed::new(self.slot)
    }

    pub(in crate::depot::map::keyed::linked) fn bind_rest<S, T, const M: usize>(
        rest: &mut [Cells<S>; M],
        record: &T,
        slot: NonZero<u32>,
    ) where
        S: Store<Option<Link>>,
        T: Homes<M>,
    {
        for (cells, home) in rest.iter_mut().zip(record.homes()) {
            let hash = home as u32;
            cells.wide().bind(Link { hash, slot });
        }
    }
}

impl<S: Store<Option<Link>>, const M: usize> Rows<'_, S, M> {
    pub(in crate::depot::map::keyed::linked) fn cut<P: Pool>(
        &mut self,
        record: &P::Record,
        listed: &Listed<P>,
    ) where
        P::Record: Cell + Homes<M>,
    {
        let hash = record.home() as u32;
        let slot = listed.slot();
        self.first.lend().locate(&Link { hash, slot }).close();
        self.cut_rest(record, listed);
    }

    pub(in crate::depot::map::keyed::linked) fn cut_rest<P: Pool>(
        &mut self,
        record: &P::Record,
        listed: &Listed<P>,
    ) where
        P::Record: Homes<M>,
    {
        let slot = listed.slot();
        for (cells, home) in self.rest.iter_mut().zip(record.homes()) {
            let hash = home as u32;
            cells.wide().locate(&Link { hash, slot }).close();
        }
    }

    fn mend<T: Cell + Homes<M>>(&mut self, record: &T, from: NonZero<u32>, slot: NonZero<u32>) {
        let hash = record.home() as u32;
        let first = self.first.lend().locate(&Link { hash, slot: from });
        first.detach().slot = slot;
        for (cells, home) in self.rest.iter_mut().zip(record.homes()) {
            let hash = home as u32;
            let side = cells.wide().locate(&Link { hash, slot: from });
            side.detach().slot = slot;
        }
    }

    pub(in crate::depot::map::keyed::linked) fn evict<P: Pool>(
        mut self,
        pool: &mut P,
        listed: Listed<P>,
    ) -> P::Record
    where
        P::Record: Cell + Homes<M>,
    {
        self.cut(pool.live(listed.live()), &listed);
        self.settle(pool, listed.slot())
    }

    pub(in crate::depot::map::keyed::linked) fn settle<P: Pool>(
        mut self,
        pool: &mut P,
        slot: NonZero<u32>,
    ) -> P::Record
    where
        P::Record: Cell + Homes<M>,
    {
        let gone = pool.take(Live::new(slot));
        self.patch(pool, gone.moved, slot);
        gone.record
    }

    pub(in crate::depot::map::keyed::linked) fn shed<P: Pool>(
        mut self,
        pool: &mut P,
        slot: NonZero<u32>,
    ) where
        P::Record: Cell + Homes<M>,
    {
        let moved = pool.shed(Live::new(slot));
        self.patch(pool, moved, slot);
    }

    fn patch<P: Pool>(&mut self, pool: &P, moved: Option<NonZero<u32>>, slot: NonZero<u32>)
    where
        P::Record: Cell + Homes<M>,
    {
        if let Some(from) = moved {
            self.mend(pool.live(Live::new(slot)), from, slot);
        }
    }
}
