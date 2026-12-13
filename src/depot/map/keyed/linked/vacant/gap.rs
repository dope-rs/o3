use std::{marker::PhantomData, num::NonZero};

use crate::depot::map::{
    Entry,
    keyed::{
        Cells, Probe, Store,
        linked::{ByLink, Link, Occupied, Table},
        pool::Pool,
        sealed::cells::{Spot, walk},
    },
};

pub(in crate::depot::map::keyed::linked) struct Gap<
    'a,
    P: Pool,
    S,
    B,
    const M: usize,
    N = NonZero<u32>,
> {
    pub(in crate::depot::map::keyed::linked) pool: &'a mut P,
    free: Spot<'a, Link, Option<Link>>,
    pub(in crate::depot::map::keyed::linked) rest: &'a mut [Cells<S>; M],
    pub(in crate::depot::map::keyed::linked) slot: N,
    pub(in crate::depot::map::keyed::linked) hash: u32,
    brand: PhantomData<B>,
}

impl<'a, P: Pool, S: Store<Option<Link>>, B, const M: usize> Gap<'a, P, S, B, M, ()> {
    pub(in crate::depot::map::keyed::linked) fn seek<Q: Probe<P::Record>>(
        table: &'a mut Table<P, S, B, M>,
        key: Q,
    ) -> Entry<Occupied<'a, P, S, B, M>, Self> {
        let test = ByLink::<_, _, 0>::new(&table.pool, key);
        let hash = test.hash;
        match walk(table.first.wide(), &test) {
            Entry::Occupied((held, _)) => {
                Entry::Occupied(Occupied::new(&mut table.pool, held, &mut table.rest))
            }
            Entry::Vacant(free) => Entry::Vacant(Self {
                pool: &mut table.pool,
                free,
                rest: &mut table.rest,
                slot: (),
                hash,
                brand: PhantomData,
            }),
        }
    }

    pub(in crate::depot::map::keyed::linked) fn at(
        self,
        slot: NonZero<u32>,
    ) -> Gap<'a, P, S, B, M> {
        Gap {
            pool: self.pool,
            free: self.free,
            rest: self.rest,
            slot,
            hash: self.hash,
            brand: self.brand,
        }
    }
}

impl<'a, P: Pool, S, B, const M: usize> Gap<'a, P, S, B, M> {
    pub(in crate::depot::map::keyed::linked) fn finish(
        self,
        seats: u32,
    ) -> Occupied<'a, P, S, B, M> {
        let held = self.free.fill(Link {
            hash: self.hash,
            slot: self.slot,
            seats,
        });
        Occupied::new(self.pool, held, self.rest)
    }
}
