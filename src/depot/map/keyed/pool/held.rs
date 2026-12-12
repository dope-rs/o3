use std::num::NonZero;

use crate::depot::{
    self,
    index::Initialized,
    map::keyed::{
        Dense,
        pool::{Cut, Handled, Listed, Live, Loose, Owner, Park, Pool, Split, Steady},
    },
};

pub struct Held<'a, O> {
    pub(in crate::depot::map::keyed) owner: &'a mut O,
    pub(in crate::depot::map::keyed) slot: NonZero<u32>,
}

type Slotted<O, X> = depot::raw::Proof<(O, NonZero<u32>), Initialized<X>>;

type Record<O> = <<O as Owner>::Pool as Pool>::Record;

type Mark<O> = <<O as Owner>::Pool as Pool>::Mark;

type Handle<O> = <<O as Owner>::Pool as Handled>::Handle;

impl<'a, O: Owner> Held<'a, O> {
    pub(in crate::depot::map::keyed) fn of(owner: &'a mut O, slot: NonZero<u32>) -> Self {
        Self { owner, slot }
    }

    pub fn from_live<X>(live: Slotted<&'a mut O, X>) -> Self {
        let (owner, slot) = live.into_inner();
        Self { owner, slot }
    }

    pub fn slot(&self) -> NonZero<u32> {
        self.slot
    }

    pub fn get(&self) -> &Record<O> {
        self.owner.pool().live(Live::new(self.slot))
    }

    pub fn get_mut(&mut self) -> &mut Record<O> {
        self.owner.pool_mut().live_mut(Live::new(self.slot))
    }

    pub fn detach(self) -> &'a mut Record<O> {
        self.owner.pool_mut().live_mut(Live::new(self.slot))
    }

    pub fn project<X>(live: Slotted<&Self, X>) -> &Record<O> {
        let (held, slot) = live.into_inner();
        held.owner.pool().live(Live::new(slot))
    }

    pub fn pool(&self) -> &O::Pool {
        self.owner.pool()
    }

    pub fn split(&mut self) -> (&mut Record<O>, <O::Pool as Split>::Side<'_>)
    where
        O::Pool: Split,
    {
        self.owner.pool_mut().split(Live::new(self.slot))
    }
}

impl<'a, O: Cut> Held<'a, O> {
    pub fn into_inner(self) -> Record<O> {
        self.owner.cut(Listed::new(self.slot));
        self.owner.take(Live::new(self.slot))
    }

    pub fn discard(self) {
        self.owner.cut(Listed::new(self.slot));
        self.owner.shed(Live::new(self.slot));
    }

    pub fn unlink(self, mark: Mark<O>) -> Loose<'a, O>
    where
        O::Pool: Park,
    {
        self.owner.cut(Listed::new(self.slot));
        self.owner.pool_mut().park(Live::new(self.slot), mark);
        Loose::of(self.owner, self.slot)
    }

    pub fn evict(&mut self, slot: NonZero<u32>) -> Option<Record<O>>
    where
        O::Pool: Steady,
    {
        if slot == self.slot {
            return None;
        }
        let slot = self.owner.pool().listed(slot)?.slot();
        Some(Held::of(&mut *self.owner, slot).into_inner())
    }
}

impl<'a, O: Owner> Held<'a, O>
where
    O::Pool: Handled,
{
    pub fn exact(owner: &'a mut O, key: Handle<O>) -> Option<Self> {
        let slot = owner.pool().exact(key)?.slot();
        Some(Self { owner, slot })
    }

    pub fn key(&self) -> Handle<O> {
        self.owner.pool().key(Live::new(self.slot))
    }
}

const _: () = {
    assert!(size_of::<Held<'_, Dense<u64>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<Held<'_, Dense<u64>>>>() == 2 * size_of::<usize>());
};
