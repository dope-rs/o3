use std::marker::PhantomData;

use crate::depot::map::{
    Entry,
    keyed::{
        Cell, Cells, Homes, Probe, Store,
        linked::{ByLink, Link, Occupied, Table, Vacant},
        pool::{Pool, Room},
        sealed::cells::{Spot, walk},
    },
};

pub(in crate::depot::map::keyed::linked) struct Gap<'a, P: Pool, S, Q, B, const M: usize> {
    pub(in crate::depot::map::keyed::linked) pool: &'a mut P,
    free: Spot<'a, Link, Option<Link>>,
    rest: &'a mut [Cells<S>; M],
    key: Q,
    hash: u32,
    brand: PhantomData<B>,
}

impl<'a, P: Pool, S: Store<Option<Link>>, Q: Probe<P::Record>, B, const M: usize>
    Gap<'a, P, S, Q, B, M>
where
    P::Record: Cell + Homes<M>,
{
    pub(in crate::depot::map::keyed::linked) fn seek(
        table: &'a mut Table<P, S, B, M>,
        key: Q,
    ) -> Entry<Occupied<'a, P, S, B, M>, Self> {
        let test = ByLink::<_, _, 0>::new(&table.pool, key);
        let hash = test.hash;
        match walk(table.first.wide(), &test) {
            Entry::Occupied((held, _)) => Entry::Occupied(Occupied {
                pool: &mut table.pool,
                held,
                rest: &mut table.rest,
                brand: PhantomData,
            }),
            Entry::Vacant(free) => Entry::Vacant(Self {
                pool: &mut table.pool,
                free,
                rest: &mut table.rest,
                key,
                hash,
                brand: PhantomData,
            }),
        }
    }

    pub(in crate::depot::map::keyed::linked) fn room(
        self,
        room: Room<P>,
    ) -> Vacant<'a, P, S, Q, B, M> {
        Vacant {
            pool: self.pool,
            room,
            free: self.free,
            rest: self.rest,
            key: self.key,
            hash: self.hash,
            brand: PhantomData,
        }
    }
}
