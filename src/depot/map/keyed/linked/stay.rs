use crate::depot::map::keyed::{
    Cell, Dense, Homes, Store,
    linked::{Gap, Link, Occupied},
    pool::{Live, Park, Pool},
};

pub struct Stay<'a, P: Pool, S, const M: usize = 0>(pub(super) Gap<'a, P, S, (), M>);

impl<'a, P: Park, S: Store<Option<Link>>, const M: usize> Stay<'a, P, S, M>
where
    P::Record: Cell + Homes<M>,
{
    pub fn hash(&self) -> u64 {
        u64::from(self.0.hash)
    }

    pub fn get(&self) -> &P::Record {
        self.0.pool.live(Live::new(self.0.slot))
    }

    pub fn get_mut(&mut self) -> &mut P::Record {
        self.0.pool.live_mut(Live::new(self.0.slot))
    }

    pub fn link(self) -> Occupied<'a, P, S, (), M> {
        let gap = self.0;
        Link::bind_rest(gap.rest, gap.pool.live(Live::new(gap.slot)), gap.slot);
        gap.pool.list(Live::new(gap.slot));
        gap.finish(0)
    }
}

const _: () = {
    type Plain<'a> = Stay<'a, Dense<Link>, Box<[Option<Link>]>>;
    assert!(size_of::<Plain<'_>>() == 6 * size_of::<usize>());
};
