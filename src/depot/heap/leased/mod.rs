use std::{marker::PhantomData, num::NonZero};

use sealed::Sealed;

use crate::{
    alloc,
    base::{cell::region, marker::ThreadBound, num::bounded},
};

pub(crate) mod sealed;

const FREE: u32 = u32::MAX;
const IDLE: u32 = FREE - 1;
const FIRED: u32 = FREE - 2;

type Slot = bounded::raw::U32<0, { u32::MAX - 1 }>;
type Brand<'id, Tag, Path> = PhantomData<*mut (&'id (), Tag, Path)>;

pub struct Storage<P: Ord, R>(Sealed<P, R>);

pub struct Store<'id, P: Ord, R, Tag, Path> {
    storage: Storage<P, R>,
    brand: Brand<'id, Tag, Path>,
}

#[repr(transparent)]
pub(crate) struct Key(NonZero<u32>, ThreadBound);

#[repr(transparent)]
pub struct Lease<'id, Tag, Path> {
    key: Key,
    brand: Brand<'id, Tag, Path>,
}

pub struct Vacancy<'a, 'id, P: Ord, R, Tag, Path> {
    core: &'a mut Sealed<P, R>,
    brand: Brand<'id, Tag, Path>,
}

pub struct Selected<'a, P: Ord, R> {
    core: &'a mut Sealed<P, R>,
    slot: Slot,
    phase: u32,
}

pub struct Minimum<'a, P: Ord, R>(&'a mut Sealed<P, R>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State<T> {
    Idle,
    Armed(T),
    Fired,
}

impl<P: Ord, R> Storage<P, R> {
    pub fn try_new(capacity: usize) -> Result<Self, alloc::Error> {
        Ok(Self(Sealed::try_new(capacity)?))
    }

    pub fn bind<'id, Tag, Path, N>(
        self,
        _: region::Seed<'id, Path, N>,
    ) -> Store<'id, P, R, Tag, Path> {
        Store {
            storage: self,
            brand: PhantomData,
        }
    }

    pub(crate) fn reserve(&mut self, item: R) -> Option<Key> {
        Some(self.0.vacant()?.lease(item))
    }

    fn selected(&mut self, key: &Key) -> Selected<'_, P, R> {
        let slot = Slot::from_one(key.0);
        Selected {
            slot,
            phase: self.0.phase(slot),
            core: &mut self.0,
        }
    }

    pub(crate) fn minimum(&mut self) -> Option<Minimum<'_, P, R>> {
        self.0.is_nonempty().then_some(Minimum(&mut self.0))
    }

    pub(crate) fn peek(&self) -> Option<&P> {
        self.0.is_nonempty().then(|| self.0.priority_at(0))
    }
}

impl<'id, P: Ord, R, Tag, Path> Store<'id, P, R, Tag, Path> {
    pub fn vacancy(&mut self) -> Option<Vacancy<'_, 'id, P, R, Tag, Path>> {
        Some(Vacancy {
            core: self.storage.0.vacant()?,
            brand: self.brand,
        })
    }

    pub fn select(&mut self, lease: &Lease<'id, Tag, Path>) -> Selected<'_, P, R> {
        self.storage.selected(&lease.key)
    }

    pub fn remove(&mut self, lease: Lease<'id, Tag, Path>) -> (R, Option<P>) {
        self.storage.0.release(lease.key)
    }

    pub fn minimum(&mut self) -> Option<Minimum<'_, P, R>> {
        self.storage.minimum()
    }

    pub fn peek(&self) -> Option<&P> {
        self.storage.peek()
    }
}

impl<'id, P: Ord, R, Tag, Path> Vacancy<'_, 'id, P, R, Tag, Path> {
    pub fn lease(self, item: R) -> Lease<'id, Tag, Path> {
        Lease {
            key: self.core.lease(item),
            brand: self.brand,
        }
    }
}

impl<'a, P: Ord, R> Selected<'a, P, R> {
    pub fn state(&self) -> State<&P> {
        match self.phase {
            IDLE => State::Idle,
            FIRED => State::Fired,
            position => State::Armed(self.core.priority_at(position)),
        }
    }

    pub fn resident(&self) -> &R {
        self.core.resident(self.slot)
    }

    pub fn set<const REPLACE: bool>(self, priority: P) -> &'a R {
        self.core.set::<REPLACE>(self.slot, self.phase, priority);
        self.core.resident(self.slot)
    }

    pub fn clear(self) -> (Option<P>, &'a R) {
        let old = self.core.clear(self.slot, self.phase);
        (old, self.core.resident(self.slot))
    }
}

impl<'a, P: Ord, R> Minimum<'a, P, R> {
    pub fn priority(&self) -> &P {
        self.0.priority_at(0)
    }

    pub fn fire(self) -> &'a R {
        self.0.fire()
    }
}

const _: () = {
    assert!(size_of::<Option<Lease<'_, (), ()>>>() == size_of::<u32>());
    assert!(size_of::<Store<'_, u128, u64, (), ()>>() == 6 * size_of::<usize>());
};
