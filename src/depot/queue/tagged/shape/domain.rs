use std::{marker, mem, num::NonZero};

use crate::{
    alloc::{self, array},
    depot::{
        capacity,
        queue::{
            group::capacity::Count,
            indexed::lanes,
            links,
            tagged::shape::{Error, fits},
        },
    },
};

/// Immutable, disjoint compact node and endpoint domains.
#[repr(C)]
pub struct Domain<H: ?Sized, C: crate::depot::raw::Count = capacity::Count, L: Copy = ()> {
    capacity: C,
    lanes: L,
    heads: marker::PhantomData<fn(&H) -> &H>,
}

impl<H: ?Sized, C: crate::depot::raw::Count, L: Copy> Copy for Domain<H, C, L> {}

impl<H: ?Sized, C: crate::depot::raw::Count, L: Copy> Clone for Domain<H, C, L> {
    fn clone(&self) -> Self {
        *self
    }
}

fn admit<C: crate::depot::raw::Count, L: crate::depot::raw::Count>(
    capacity: C,
    lanes: L,
) -> Result<(), Error<C, L>> {
    if !fits(capacity.count().raw(), lanes.count().raw()) {
        return Err(Error::Overlap { capacity, lanes });
    }
    Ok(())
}

impl<H: ?Sized, C: crate::depot::raw::Count, L: Copy> Domain<H, C, L> {
    const fn build(capacity: C, lanes: L) -> Self {
        Self {
            capacity,
            lanes,
            heads: marker::PhantomData,
        }
    }

    pub const fn capacity(self) -> C {
        self.capacity
    }
}

impl<H, C: crate::depot::raw::Count, L: crate::depot::raw::Count> Domain<[H], C, L> {
    pub fn try_from(capacity: C, lanes: L) -> Result<Self, Error<C, L>> {
        admit(capacity, lanes)?;
        Ok(Self::build(capacity, lanes))
    }

    pub const fn bounded(capacity: C, lanes: L) -> Self {
        const { assert!(fits(C::MAX, L::MAX)) };
        Self::build(capacity, lanes)
    }

    pub(in crate::depot) const fn lanes(self) -> L {
        self.lanes
    }
}

impl<H, const N: usize, C: crate::depot::raw::Count> Domain<[H; N], C> {
    pub fn new(capacity: C) -> Self {
        const {
            assert!(N <= u32::MAX as usize);
            assert!(fits(C::MAX, N as u32));
        }
        Self::build(capacity, ())
    }
}

impl<H, const N: usize> Domain<[H; N]> {
    pub(in crate::depot::queue) fn group(count: Count<N>) -> Self {
        Self::build(count.count(), ())
    }

    pub fn try_from(capacity: capacity::Count) -> Result<Self, Error> {
        let lanes = capacity::Count::try_from(N).map_err(|error| Error::Lanes {
            capacity,
            lanes: error.requested(),
        })?;
        admit(capacity, lanes)?;
        Ok(Self::build(capacity, ()))
    }
}

const _: () = {
    assert!(mem::size_of::<Domain<[links::raw::Chain; 2]>>() == mem::size_of::<u32>());
    assert!(
        mem::size_of::<Domain<[links::raw::Chain], capacity::Count, capacity::Count>>()
            == 2 * mem::size_of::<u32>()
    );
    assert!(
        mem::size_of::<Domain<[links::raw::Chain], NonZero<u32>, NonZero<u32>>>()
            == 2 * mem::size_of::<u32>()
    );
    assert!(
        mem::size_of::<Option<Domain<[links::raw::Chain], NonZero<u32>, NonZero<u32>>>>()
            == 2 * mem::size_of::<u32>()
    );
};

impl<C: crate::depot::raw::Count, const N: usize> Domain<[links::raw::Chain; N], C> {
    /// Allocates detached hooks at their final addresses; payloads remain uninitialized.
    pub fn allocate<T>(
        self,
    ) -> Result<array::raw::Block<lanes::Value<T>, Self, [links::raw::Chain; N]>, alloc::Error>
    {
        let block = array::raw::Block::<mem::MaybeUninit<lanes::Value<T>>, _, _>::try_new(
            self,
            [const { links::raw::Chain::new() }; N],
        )?;
        Ok(lanes::Value::initialize(block))
    }
}
