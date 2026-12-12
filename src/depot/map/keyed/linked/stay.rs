use std::{marker::PhantomData, num::NonZero};

use crate::depot::map::keyed::{
    Cell, Cells, Dense, Homes, Store,
    linked::{Link, Occupied},
    pool::{Live, Park, Pool},
    sealed::cells::Spot,
};

pub struct Stay<'a, P: Pool, S, const M: usize = 0> {
    pub(in crate::depot::map::keyed::linked) pool: &'a mut P,
    pub(in crate::depot::map::keyed::linked) free: Spot<'a, Link, Option<Link>>,
    pub(in crate::depot::map::keyed::linked) rest: &'a mut [Cells<S>; M],
    pub(in crate::depot::map::keyed::linked) slot: NonZero<u32>,
    pub(in crate::depot::map::keyed::linked) hash: u32,
}

impl<'a, P: Park, S: Store<Option<Link>>, const M: usize> Stay<'a, P, S, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn hash(&self) -> u64 {
        u64::from(self.hash)
    }

    pub fn get(&self) -> &P::Record {
        self.pool.live(Live::new(self.slot))
    }

    pub fn get_mut(&mut self) -> &mut P::Record {
        self.pool.live_mut(Live::new(self.slot))
    }

    pub fn link(self) -> Occupied<'a, P, S, (), M> {
        Link::bind_rest(self.rest, self.pool.live(Live::new(self.slot)), self.slot);
        self.pool.list(Live::new(self.slot));
        Occupied {
            pool: self.pool,
            held: self.free.fill(Link {
                hash: self.hash,
                slot: self.slot,
            }),
            rest: self.rest,
            brand: PhantomData,
        }
    }
}

const _: () = {
    type Plain<'a> = Stay<'a, Dense<Link>, Box<[Option<Link>]>>;
    assert!(size_of::<Plain<'_>>() == 7 * size_of::<usize>());
};
