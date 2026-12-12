use std::{marker::PhantomData, num::NonZero};

use crate::{
    base::cell::region,
    depot::map::{
        Entry,
        keyed::{
            Dense, Full, Store,
            pool::{Allot, Handled, Held, Live, Pool, Steady},
            spool::{self, Spool, Stamp, Tie, Tied},
        },
    },
};

pub struct Scope<'a, 'id, P, K, F, S: Store<Option<Tie<K>>>> {
    spool: &'a mut Spool<P, K, F, S>,
    brand: PhantomData<region::Seed<'id>>,
}

pub struct Lease<'id, P> {
    slot: NonZero<u32>,
    brand: PhantomData<region::Seed<'id>>,
    pool: PhantomData<fn(P) -> P>,
}

pub struct Fresh<'id, P> {
    slot: NonZero<u32>,
    brand: PhantomData<region::Seed<'id>>,
    pool: PhantomData<fn(P) -> P>,
}

pub struct Vacant<'s, 'id, P: Pool, K, F, S: Store<Option<Tie<K>>>> {
    free: spool::Vacant<'s, P, K, F, S>,
    brand: PhantomData<region::Seed<'id>>,
}

pub struct Staged<'s, 'id, P, K, F, S: Store<Option<Tie<K>>>> {
    held: Held<'s, Spool<P, K, F, S>>,
    brand: PhantomData<region::Seed<'id>>,
}

pub struct Retire<'a, 'id, P, K, F, S: Store<Option<Tie<K>>>> {
    spool: &'a mut Spool<P, K, F, S>,
    brand: PhantomData<region::Seed<'id>>,
}

type Found<'s, 'id, P, K, F, S> = Entry<Lease<'id, P>, Vacant<'s, 'id, P, K, F, S>>;

type Boxed = Box<[Option<Tie<u32>>]>;

const _: () = {
    assert!(size_of::<Scope<'_, '_, (), u32, (), [Option<Tie<u32>>; 1]>>() == size_of::<usize>());
    assert!(size_of::<Retire<'_, '_, (), u32, (), [Option<Tie<u32>>; 1]>>() == size_of::<usize>());
    assert!(size_of::<Lease<'_, ()>>() == size_of::<u32>());
    assert!(size_of::<Option<Lease<'_, ()>>>() == size_of::<u32>());
    assert!(size_of::<Fresh<'_, ()>>() == size_of::<u32>());
    assert!(size_of::<Option<Fresh<'_, ()>>>() == size_of::<u32>());
    assert!(size_of::<Staged<'_, '_, Dense<u64>, u32, Boxed, Boxed>>() == 2 * size_of::<usize>());
};

impl<'a, 'id, P, K, F, S> Scope<'a, 'id, P, K, F, S>
where
    P: Steady,
    K: Stamp,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    pub const fn new(spool: &'a mut Spool<P, K, F, S>, _: region::Seed<'id>) -> Self {
        Self {
            spool,
            brand: PhantomData,
        }
    }

    pub fn find(&self, key: K) -> Option<Lease<'id, P>> {
        Some(Lease {
            slot: self.spool.slot(key)?,
            brand: PhantomData,
            pool: PhantomData,
        })
    }

    pub fn entry(&mut self, key: K) -> Result<Found<'_, 'id, P, K, F, S>, Full>
    where
        P: Allot,
    {
        match self.spool.entry(key)? {
            Entry::Occupied(found) => Ok(Entry::Occupied(Lease {
                slot: found.slot(),
                brand: PhantomData,
                pool: PhantomData,
            })),
            Entry::Vacant(free) => Ok(Entry::Vacant(Vacant {
                free,
                brand: PhantomData,
            })),
        }
    }

    pub fn get(&self, lease: &Lease<'id, P>) -> &P::Record {
        self.spool.pool.live(Live::new(lease.slot))
    }

    pub fn get_mut(&mut self, lease: &Lease<'id, P>) -> &mut P::Record {
        self.spool.pool.live_mut(Live::new(lease.slot))
    }

    pub fn retire(self) -> Retire<'a, 'id, P, K, F, S> {
        Retire {
            spool: self.spool,
            brand: PhantomData,
        }
    }
}

impl<'id, P: Handled, K, F, S: Store<Option<Tie<K>>>> Scope<'_, 'id, P, K, F, S> {
    pub fn exact(&self, key: P::Handle) -> Option<Lease<'id, P>> {
        Some(Lease {
            slot: self.spool.pool.exact(key)?.slot(),
            brand: PhantomData,
            pool: PhantomData,
        })
    }

    pub fn key(&self, lease: &Lease<'id, P>) -> P::Handle {
        self.spool.pool.key(Live::new(lease.slot))
    }
}

impl<P> Lease<'_, P> {
    pub const fn slot(&self) -> NonZero<u32> {
        self.slot
    }
}

impl<'s, 'id, P, K, F, S> Vacant<'s, 'id, P, K, F, S>
where
    P: Steady,
    K: Stamp,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    pub fn key(&self) -> K {
        self.free.key()
    }

    pub fn slot(&self) -> NonZero<u32> {
        self.free.slot()
    }

    pub fn insert(self, record: P::Record) -> Staged<'s, 'id, P, K, F, S> {
        Staged {
            held: self.free.insert(record),
            brand: PhantomData,
        }
    }
}

impl<'id, P, K, F, S> Staged<'_, 'id, P, K, F, S>
where
    P: Steady,
    K: Stamp,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    pub fn get(&self) -> &P::Record {
        self.held.get()
    }

    pub fn get_mut(&mut self) -> &mut P::Record {
        self.held.get_mut()
    }

    pub fn publish(self) -> (Lease<'id, P>, Fresh<'id, P>) {
        let slot = self.held.slot();
        (
            Lease {
                slot,
                brand: PhantomData,
                pool: PhantomData,
            },
            Fresh {
                slot,
                brand: PhantomData,
                pool: PhantomData,
            },
        )
    }

    pub fn into_inner(self) -> P::Record
    where
        P::Record: Tied<K>,
    {
        self.held.into_inner()
    }

    pub fn discard(self)
    where
        P::Record: Tied<K>,
    {
        self.held.discard();
    }
}

impl<'id, P, K, F, S> Retire<'_, 'id, P, K, F, S>
where
    P: Steady,
    K: Stamp,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    pub fn occupied(&mut self, fresh: Fresh<'id, P>) -> Held<'_, Spool<P, K, F, S>> {
        Held::of(self.spool, fresh.slot)
    }
}
