use std::num::NonZero;

use crate::depot::map::{
    Entry,
    keyed::{
        Dense,
        pool::{Cut, Handled, Held, Live, Owner, Park, Pool, Sight},
    },
};

pub struct Loose<'a, O> {
    pub(in crate::depot::map::keyed) owner: &'a mut O,
    pub(in crate::depot::map::keyed) slot: NonZero<u32>,
}

type Record<O> = <<O as Owner>::Pool as Pool>::Record;

type Mark<O> = <<O as Owner>::Pool as Pool>::Mark;

type Handle<O> = <<O as Owner>::Pool as Handled>::Handle;

type Lodged<'a, O> = Entry<Held<'a, O>, (Loose<'a, O>, Mark<O>)>;

impl<'a, O: Owner> Loose<'a, O> {
    pub(in crate::depot::map::keyed) fn of(owner: &'a mut O, slot: NonZero<u32>) -> Self {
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
}

impl<O: Cut> Loose<'_, O> {
    pub fn into_inner(self) -> Record<O> {
        self.owner.take(Live::new(self.slot))
    }

    pub fn discard(self) {
        self.owner.shed(Live::new(self.slot));
    }
}

impl<'a, O: Owner> Loose<'a, O>
where
    O::Pool: Park,
{
    pub fn found(owner: &'a mut O, key: Handle<O>) -> Option<Lodged<'a, O>>
    where
        O::Pool: Handled,
    {
        let Sight { live, mark } = owner.pool().found(key)?;
        let slot = live.slot();
        Some(match mark {
            None => Entry::Occupied(Held::of(owner, slot)),
            Some(mark) => Entry::Vacant((Self::of(owner, slot), mark)),
        })
    }

    pub fn lodged(owner: &'a mut O, slot: NonZero<u32>) -> Option<Lodged<'a, O>> {
        if let Some(listed) = owner.pool().listed(slot) {
            return Some(Entry::Occupied(Held::of(owner, listed.slot())));
        }
        let mark = owner.pool().parked(slot)?;
        Some(Entry::Vacant((Self::of(owner, slot), mark)))
    }

    pub fn set(&mut self, mark: Mark<O>) {
        self.owner.pool_mut().set(Live::new(self.slot), mark);
    }

    pub fn key(&self) -> Handle<O>
    where
        O::Pool: Handled,
    {
        self.owner.pool().key(Live::new(self.slot))
    }
}

const _: () = assert!(size_of::<Loose<'_, Dense<u64>>>() == 2 * size_of::<usize>());
