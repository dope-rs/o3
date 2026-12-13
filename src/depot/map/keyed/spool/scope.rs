use std::{marker::PhantomData, num::NonZero};

use crate::{base::cell::region, depot::map::keyed::spool};

pub struct Scope<'a, 'id, O> {
    pub(super) spool: &'a mut O,
    brand: PhantomData<region::Seed<'id>>,
}

pub struct Lease<'id, P> {
    slot: NonZero<u32>,
    brand: PhantomData<region::Seed<'id>>,
    pool: PhantomData<fn(P) -> P>,
}

pub struct Fresh<'id, P>(pub(super) Lease<'id, P>);

pub struct Retire<'a, 'id, O> {
    pub(super) spool: &'a mut O,
    brand: PhantomData<region::Seed<'id>>,
}

const _: () = {
    assert!(size_of::<Scope<'_, '_, ()>>() == size_of::<usize>());
    assert!(size_of::<Retire<'_, '_, ()>>() == size_of::<usize>());
    assert!(size_of::<Lease<'_, ()>>() == size_of::<u32>());
    assert!(size_of::<Option<Lease<'_, ()>>>() == size_of::<u32>());
    assert!(size_of::<Fresh<'_, ()>>() == size_of::<u32>());
    assert!(size_of::<Option<Fresh<'_, ()>>>() == size_of::<u32>());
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

impl<'id, P> Lease<'id, P> {
    pub(super) fn new(slot: NonZero<u32>) -> Self {
        Self {
            slot,
            brand: PhantomData,
            pool: PhantomData,
        }
    }

    pub(super) fn publish(slot: NonZero<u32>) -> spool::Issued<'id, P> {
        (Self::new(slot), Fresh(Self::new(slot)))
    }

    pub const fn slot(&self) -> NonZero<u32> {
        self.slot
    }
}
