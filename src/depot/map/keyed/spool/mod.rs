use std::num::NonZero;

use crate::depot::map::{
    Entry,
    keyed::{
        Cell, Cells, Dense, Full, Key, Probe, Store, inline,
        pool::{Allot, Cut, Handled, Held, Listed, Live, Owner, Pool, Room, Steady},
        ring::{Place, Ring, Serial},
    },
};

pub mod scope;

pub trait Stamp: Copy + Eq {
    fn ordinal(self) -> u64;
    fn hash(self) -> u64;
}

pub trait Tied<K> {
    fn stamp(&self) -> K;
}

pub struct Tie<K> {
    key: K,
    slot: NonZero<u32>,
}

pub struct Spool<P, K, F, S: Store<Option<Tie<K>>>> {
    ring: Ring<Tie<K>, F, S, ()>,
    pool: P,
}

pub struct Vacant<'a, P: Pool, K, F, S: Store<Option<Tie<K>>>> {
    spool: &'a mut Spool<P, K, F, S>,
    room: Room<P>,
    key: K,
    place: Place,
}

#[derive(Clone, Copy)]
struct Seek<K>(K);

type Found<'a, P, K, F, S> = Entry<Held<'a, Spool<P, K, F, S>>, Vacant<'a, P, K, F, S>>;

type Boxed<K> = Box<[Option<Tie<K>>]>;

type Plain<K> = Spool<Dense<u64>, K, Boxed<K>, Boxed<K>>;

const _: () = {
    assert!(size_of::<Tie<u32>>() == 2 * size_of::<u32>());
    assert!(size_of::<Option<Tie<u32>>>() == 2 * size_of::<u32>());
    assert!(size_of::<Option<Tie<u64>>>() == 2 * size_of::<u64>());
    assert!(size_of::<Seek<u64>>() == size_of::<u64>());
    assert!(size_of::<Held<'_, Plain<u32>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<Held<'_, Plain<u32>>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Vacant<'_, Dense<u64>, u32, Boxed<u32>, Boxed<u32>>>() == 4 * size_of::<usize>());
};

impl<K: Stamp> Cell for Tie<K> {
    fn home(&self) -> u64 {
        self.key.hash()
    }
}

impl<K: Stamp> Probe<Tie<K>> for Seek<K> {
    fn hash(self) -> u64 {
        self.0.hash()
    }

    fn same(self, item: &Tie<K>) -> Option<&Tie<K>> {
        (item.key == self.0).then_some(item)
    }
}

impl<K: Stamp> Key<Tie<K>> for Seek<K> {
    type Rest = NonZero<u32>;

    fn make(self, rest: NonZero<u32>) -> Tie<K> {
        Tie {
            key: self.0,
            slot: rest,
        }
    }
}

impl<K: Stamp> Serial<Tie<K>> for Seek<K> {
    fn ordinal(self) -> u64 {
        self.0.ordinal()
    }
}

impl<P, K, F, S> Spool<P, K, F, S>
where
    P: Steady,
    K: Stamp,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    pub const fn new(pool: P, front: Cells<F>, rest: inline::Table<Tie<K>, S>) -> Self {
        Self {
            ring: Ring::new(front, rest),
            pool,
        }
    }

    pub const fn pool(&self) -> &P {
        &self.pool
    }

    pub fn slot(&self, key: K) -> Option<NonZero<u32>> {
        Some(self.ring.get(Seek(key))?.slot)
    }

    pub fn get(&self, key: K) -> Option<&P::Record> {
        let slot = self.ring.get(Seek(key))?.slot;
        Some(self.pool.live(Live::new(slot)))
    }

    pub fn get_mut(&mut self, key: K) -> Option<&mut P::Record> {
        let slot = self.ring.get(Seek(key))?.slot;
        Some(self.pool.live_mut(Live::new(slot)))
    }

    pub fn found(&self, key: K) -> Option<(P::Handle, &P::Record)>
    where
        P: Handled,
    {
        let slot = self.ring.get(Seek(key))?.slot;
        Some((
            self.pool.key(Live::new(slot)),
            self.pool.live(Live::new(slot)),
        ))
    }

    pub fn occupied(&mut self, key: K) -> Option<Held<'_, Self>> {
        let slot = self.ring.get(Seek(key))?.slot;
        Some(Held::of(self, slot))
    }

    pub fn entry(&mut self, key: K) -> Result<Found<'_, P, K, F, S>, Full>
    where
        P: Allot,
    {
        match self.ring.seek(Seek(key))? {
            Entry::Occupied(tie) => {
                let slot = tie.slot;
                Ok(Entry::Occupied(Held::of(self, slot)))
            }
            Entry::Vacant(place) => match Room::of(&self.pool) {
                Some(room) => Ok(Entry::Vacant(Vacant {
                    spool: self,
                    room,
                    key,
                    place,
                })),
                None => Err(Full),
            },
        }
    }

    pub fn remove(&mut self, key: K) -> Option<P::Record> {
        let slot = self.ring.remove(Seek(key))?.slot;
        Some(self.pool.take(Live::new(slot)).record)
    }

    pub fn held(&mut self, slot: NonZero<u32>) -> Option<Held<'_, Self>> {
        let slot = self.pool.listed(slot)?.slot();
        Some(Held::of(self, slot))
    }
}

impl<P, K, F, S> Owner for Spool<P, K, F, S>
where
    P: Steady,
    S: Store<Option<Tie<K>>>,
{
    type Pool = P;

    fn pool(&self) -> &P {
        &self.pool
    }

    fn pool_mut(&mut self) -> &mut P {
        &mut self.pool
    }
}

impl<P, K, F, S> Cut for Spool<P, K, F, S>
where
    P: Steady,
    P::Record: Tied<K>,
    K: Stamp,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    fn cut(&mut self, slot: Listed<P>) {
        let key = self.pool.live(slot.live()).stamp();
        self.ring.cut(Seek(key));
    }

    fn take(&mut self, slot: Live<P>) -> P::Record {
        self.pool.take(slot).record
    }

    fn shed(&mut self, slot: Live<P>) {
        self.pool.shed(slot);
    }
}

impl<'a, P, K, F, S> Vacant<'a, P, K, F, S>
where
    P: Steady,
    K: Stamp,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    pub fn key(&self) -> K {
        self.key
    }

    pub fn pool(&self) -> &P {
        &self.spool.pool
    }

    pub fn slot(&self) -> NonZero<u32> {
        self.room.slot()
    }

    pub fn insert(self, record: P::Record) -> Held<'a, Spool<P, K, F, S>> {
        let slot = self.room.slot();
        self.spool.pool.fill(self.room, record);
        self.spool.ring.seat(self.place, Seek(self.key).make(slot));
        Held::of(self.spool, slot)
    }
}
