use std::num::NonZero;

use crate::depot::map::keyed::{
    Dense,
    pool::{
        Cut, Evict, Handle, Handled, Listed, Live, Mark, Owner, Park, Pool, Record, Split, Steady,
    },
};

pub struct Held<'a, O, const LISTED: bool = true> {
    pub(in crate::depot::map::keyed) owner: &'a mut O,
    pub(in crate::depot::map::keyed) slot: NonZero<u32>,
}

impl<'a, O: Owner, const LISTED: bool> Held<'a, O, LISTED> {
    pub(in crate::depot::map::keyed) fn of(owner: &'a mut O, slot: NonZero<u32>) -> Self {
        Self { owner, slot }
    }

    pub fn slot(&self) -> NonZero<u32> {
        self.slot
    }

    pub fn get(&self) -> &Record<O> {
        self.pool().live(Live::new(self.slot))
    }

    pub fn pool(&self) -> &O::Pool {
        self.owner.pool()
    }

    pub fn key(&self) -> Handle<O>
    where
        O::Pool: Handled,
    {
        self.pool().key(Live::new(self.slot))
    }
}

impl<O: Cut, const LISTED: bool> Held<'_, O, LISTED> {
    pub fn get_mut(&mut self) -> &mut Record<O> {
        self.owner.pool_mut().live_mut(Live::new(self.slot))
    }

    pub fn into_inner(self) -> Record<O> {
        let (owner, live) = release(self);
        owner.take(live)
    }

    pub fn discard(self) {
        let (owner, live) = release(self);
        owner.shed(live);
    }
}

fn release<O: Cut, const LISTED: bool>(held: Held<'_, O, LISTED>) -> (&mut O, Live<O::Pool>) {
    if LISTED {
        held.owner.cut(Listed::new(held.slot));
    }
    (held.owner, Live::new(held.slot))
}

impl<O: Cut> Held<'_, O, false>
where
    O::Pool: Park,
{
    pub fn set(&mut self, mark: Mark<O>) {
        self.owner.pool_mut().set(Live::new(self.slot), mark);
    }
}

impl<'a, O: Cut> Held<'a, O> {
    pub fn detach(self) -> &'a mut Record<O> {
        self.owner.pool_mut().live_mut(Live::new(self.slot))
    }

    pub fn split(&mut self) -> (&mut Record<O>, <O::Pool as Split>::Side<'_>)
    where
        O::Pool: Split,
    {
        self.owner.pool_mut().split(Live::new(self.slot))
    }

    pub fn unlink(self, mark: Mark<O>) -> Held<'a, O, false>
    where
        O::Pool: Park,
    {
        let (owner, live) = release(self);
        let slot = live.slot();
        owner.pool_mut().park(live, mark);
        Held::of(owner, slot)
    }
}

impl<'a, O: Cut + Evict> Held<'a, O> {
    pub fn evict(&mut self, slot: NonZero<u32>) -> Option<Record<O>>
    where
        O::Pool: Steady,
    {
        if slot == self.slot {
            return None;
        }
        Some(self.owner.held(slot)?.into_inner())
    }
}

const _: () = {
    assert!(size_of::<Held<'_, Dense<u64>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Held<'_, Dense<u64>, false>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<Held<'_, Dense<u64>>>>() == 2 * size_of::<usize>());
};
