use std::{marker, mem, num::NonZero};

use crate::{
    alloc::{self, array},
    depot::{
        capacity,
        queue::{
            indexed::lanes,
            links,
            tagged::{self, shape::Error},
        },
    },
};

/// Immutable, disjoint compact node and endpoint domains.
#[repr(C)]
pub struct Domain<
    H: ?Sized = [links::raw::Chain],
    C: crate::depot::raw::Count = capacity::Count,
    L: crate::depot::raw::Count = capacity::Count,
> {
    capacity: C,
    lanes: L,
    heads: marker::PhantomData<fn(&H) -> &H>,
}

impl<H: ?Sized, C: crate::depot::raw::Count, L: crate::depot::raw::Count> Copy for Domain<H, C, L> {}

impl<H: ?Sized, C: crate::depot::raw::Count, L: crate::depot::raw::Count> Clone
    for Domain<H, C, L>
{
    fn clone(&self) -> Self {
        *self
    }
}

impl<H: ?Sized, C: crate::depot::raw::Count, L: crate::depot::raw::Count> Domain<H, C, L> {
    fn admit(self) -> Result<Self, Error<C, L>> {
        let Self {
            capacity, lanes, ..
        } = self;
        if u64::from(capacity.count().raw()) + u64::from(lanes.count().raw())
            > u64::from(u32::MAX) + 1
        {
            return Err(Error::Overlap { capacity, lanes });
        }
        Ok(self)
    }

    pub const fn capacity(self) -> C {
        self.capacity
    }

    pub(in crate::depot) const fn lanes(self) -> L {
        self.lanes
    }
}

impl<H, C: crate::depot::raw::Count, L: crate::depot::raw::Count> Domain<[H], C, L> {
    pub fn try_from(capacity: C, lanes: L) -> Result<Self, Error<C, L>> {
        Self {
            capacity,
            lanes,
            heads: marker::PhantomData,
        }
        .admit()
    }

    pub const fn bounded(capacity: C, lanes: L) -> Self {
        const { assert!(C::MAX as u64 + L::MAX as u64 <= u32::MAX as u64 + 1) };
        Self {
            capacity,
            lanes,
            heads: marker::PhantomData,
        }
    }
}

impl<H, const N: usize, C: crate::depot::raw::Count> Domain<[H; N], C> {
    pub fn new(capacity: C) -> Self {
        const {
            assert!(N <= u32::MAX as usize);
            assert!(C::MAX as u64 + N as u64 <= u32::MAX as u64 + 1);
        }
        Self {
            capacity,
            lanes: capacity::Count::new(N as u32),
            heads: marker::PhantomData,
        }
    }
}

impl<H, const N: usize> Domain<[H; N]> {
    pub fn try_from(capacity: capacity::Count) -> Result<Self, Error> {
        let lanes = capacity::Count::try_from(N).map_err(|error| Error::Lanes {
            capacity,
            lanes: error.requested(),
        })?;
        Self {
            capacity,
            lanes,
            heads: marker::PhantomData,
        }
        .admit()
    }
}

// SAFETY: Domain retains the immutable count consumed by its allocation.
unsafe impl<H: ?Sized, C: crate::depot::raw::Count, L: crate::depot::raw::Count> alloc::raw::Extent
    for Domain<H, C, L>
{
    fn len(&self) -> usize {
        self.capacity.count().get()
    }
}

const _: () = {
    assert!(mem::size_of::<Domain>() == 2 * mem::size_of::<u32>());
    assert!(mem::size_of::<Domain<[links::raw::Chain; 2]>>() == mem::size_of::<Domain>());
    assert!(
        mem::size_of::<Domain<[links::raw::Chain], NonZero<u32>, NonZero<u32>>>()
            == mem::size_of::<Domain>()
    );
    assert!(
        mem::size_of::<Option<Domain<[links::raw::Chain], NonZero<u32>, NonZero<u32>>>>()
            == mem::size_of::<Domain>()
    );
};

impl<C: crate::depot::raw::Count, const N: usize> Domain<[links::raw::Chain; N], C> {
    /// Allocates detached hooks at their final addresses; payloads remain uninitialized.
    pub fn allocate<T>(
        self,
    ) -> Result<array::raw::Block<lanes::Value<T>, Self, [links::raw::Chain; N]>, alloc::Error>
    {
        let mut block = array::raw::Block::<mem::MaybeUninit<lanes::Value<T>>, _, _>::try_new(
            self,
            [const { links::raw::Chain::new() }; N],
        )?;
        for (offset, node) in block.iter_mut().enumerate() {
            // SAFETY: the admitted u32 extent excludes Index::END at every allocated offset.
            let index = unsafe { links::Index::new_usize(offset) };
            // SAFETY: this unpublished final row owns its hook; its payload is MaybeUninit<T>.
            unsafe { (&raw mut (*node.as_mut_ptr()).hook).write(tagged::raw::Hook::new(index)) };
        }
        // SAFETY: every hook is initialized; UnsafeCell<MaybeUninit<T>> needs no payload writes.
        Ok(unsafe { block.assume_init() })
    }
}
