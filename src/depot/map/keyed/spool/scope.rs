use std::{marker::PhantomData, num::NonZero};

use crate::{
    base::cell::region,
    depot::capacity::Full,
    depot::map::{
        Entry,
        keyed::{
            Cell, Dense, Store,
            pool::{Allot, Handled, Held, Live, Pool, Steady},
            ring::Serial,
            spool::{self, Spool, Tie},
        },
    },
};

pub struct Scope<'a, 'id, O> {
    pub(super) spool: &'a mut O,
    brand: PhantomData<region::Seed<'id>>,
}

pub struct Lease<'id, P> {
    slot: NonZero<u32>,
    brand: PhantomData<region::Seed<'id>>,
    pool: PhantomData<fn(P) -> P>,
}

pub struct Fresh<'id, P, O = ()> {
    pub(super) slot: NonZero<u32>,
    brand: PhantomData<region::Seed<'id>>,
    pool: PhantomData<fn(P) -> P>,
    owner: PhantomData<fn(O) -> O>,
}

pub struct Vacant<'s, 'id, P: Pool, K, F, S: Store<Option<Tie<K>>>> {
    free: spool::Vacant<'s, P, K, F, S>,
    brand: PhantomData<region::Seed<'id>>,
}

pub struct Staged<'s, 'id, P, K, F, S: Store<Option<Tie<K>>>> {
    held: Held<'s, Spool<P, K, F, S>>,
    brand: PhantomData<region::Seed<'id>>,
}

pub struct Retire<'a, 'id, O> {
    pub(super) spool: &'a mut O,
    brand: PhantomData<region::Seed<'id>>,
}

type Found<'s, 'id, P, K, F, S> = Entry<Lease<'id, P>, Vacant<'s, 'id, P, K, F, S>>;

type Boxed = Box<[Option<Tie<u32>>]>;

const _: () = {
    assert!(size_of::<Scope<'_, '_, ()>>() == size_of::<usize>());
    assert!(size_of::<Retire<'_, '_, ()>>() == size_of::<usize>());
    assert!(size_of::<Lease<'_, ()>>() == size_of::<u32>());
    assert!(size_of::<Option<Lease<'_, ()>>>() == size_of::<u32>());
    assert!(size_of::<Fresh<'_, ()>>() == size_of::<u32>());
    assert!(size_of::<Option<Fresh<'_, ()>>>() == size_of::<u32>());
    assert!(size_of::<Staged<'_, '_, Dense<u64>, u32, Boxed, Boxed>>() == 2 * size_of::<usize>());
};

impl<'a, 'id, O> Scope<'a, 'id, O> {
    pub const fn new(spool: &'a mut O, _: region::Seed<'id>) -> Self {
        Self {
            spool,
            brand: PhantomData,
        }
    }

    pub fn retire(self) -> Retire<'a, 'id, O> {
        Retire {
            spool: self.spool,
            brand: PhantomData,
        }
    }
}

impl<'id, P, K, F, S> Scope<'_, 'id, Spool<P, K, F, S>>
where
    P: Steady,
    K: Serial + Cell + Eq,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    pub fn find(&self, key: K) -> Option<Lease<'id, P>> {
        Some(Lease::new(self.spool.slot(key)?))
    }

    pub fn entry(&mut self, key: K) -> Result<Found<'_, 'id, P, K, F, S>, Full>
    where
        P: Allot,
    {
        match self.spool.entry(key)? {
            Entry::Occupied(found) => Ok(Entry::Occupied(Lease::new(found.slot()))),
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
}

impl<'id, P: Handled, K, F, S: Store<Option<Tie<K>>>> Scope<'_, 'id, Spool<P, K, F, S>> {
    pub fn exact(&self, key: P::Handle) -> Option<Lease<'id, P>> {
        Some(Lease::new(self.spool.pool.exact(key)?.slot()))
    }

    pub fn key(&self, lease: &Lease<'id, P>) -> P::Handle {
        self.spool.pool.key(Live::new(lease.slot))
    }
}

impl<'id, P> Lease<'id, P> {
    pub(super) fn new(slot: NonZero<u32>) -> Self {
        Self {
            slot,
            brand: PhantomData,
            pool: PhantomData,
        }
    }

    pub(super) fn publish<O>(slot: NonZero<u32>) -> spool::Issued<'id, P, O> {
        (
            Self::new(slot),
            Fresh {
                slot,
                brand: PhantomData,
                pool: PhantomData,
                owner: PhantomData,
            },
        )
    }

    pub const fn slot(&self) -> NonZero<u32> {
        self.slot
    }
}

impl<'s, 'id, P, K, F, S> Vacant<'s, 'id, P, K, F, S>
where
    P: Steady,
    K: Cell + Copy + Eq,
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
    K: Serial + Cell + Eq,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    pub fn get(&self) -> &P::Record {
        self.held.get()
    }

    pub fn get_mut(&mut self) -> &mut P::Record {
        self.held.get_mut()
    }

    pub fn publish(self) -> spool::Issued<'id, P, Spool<P, K, F, S>> {
        Lease::publish(self.held.slot())
    }

    pub fn into_inner(self) -> P::Record {
        self.held.into_inner()
    }

    pub fn discard(self) {
        self.held.discard();
    }
}

impl<'id, P, K, F, S> Retire<'_, 'id, Spool<P, K, F, S>>
where
    P: Steady,
    K: Serial + Cell + Eq,
    F: Store<Option<Tie<K>>>,
    S: Store<Option<Tie<K>>>,
{
    pub fn occupied(
        &mut self,
        fresh: Fresh<'id, P, Spool<P, K, F, S>>,
    ) -> Held<'_, Spool<P, K, F, S>> {
        Held::of(self.spool, fresh.slot)
    }

    pub fn evict(&mut self, fresh: Fresh<'id, P, Spool<P, K, F, S>>) -> P::Record {
        self.occupied(fresh).into_inner()
    }
}
