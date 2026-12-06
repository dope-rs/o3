use std::{marker, num};

use crate::{
    alloc,
    buffer::{pool, pool::owners},
};

/// Immutable geometry admitted for one exact backing kind.
#[repr(C)]
pub(in crate::buffer::pool) struct Shape<K> {
    slots: u32,
    capacity: num::NonZero<u32>,
    data_offset: num::NonZero<usize>,
    kind: marker::PhantomData<K>,
}

impl<L: Into<pool::Layout>> Shape<owners::Plain<L>> {
    pub(in crate::buffer::pool::owners) fn new(logical: L) -> Self {
        let public = logical.into();
        Self {
            slots: public.slots(),
            capacity: public.capacity(),
            data_offset: pool::Layout::offset::<owners::Plain>(public.slots()),
            kind: marker::PhantomData,
        }
    }
}

impl Shape<owners::Resident<'_>> {
    pub(in crate::buffer::pool::owners) fn try_new(
        logical: pool::Tally,
    ) -> Result<Self, pool::LayoutError> {
        let (public, tally) = logical.into_parts();
        let slots = public.slots();
        let capacity = public.capacity().get();
        let count = u128::from(slots);
        let bytes = count * u128::from(capacity);
        let cells = pool::Layout::offset::<owners::Resident<'_>>(slots);
        let accounts =
            size_of::<owners::Accounts>() + tally as usize * size_of::<owners::Account>();
        let offset = cells.saturating_add(accounts);
        let max = alloc::raw::Layout::<owners::Header>::MAX;
        if offset.get() as u128 + bytes > max {
            return Err(pool::LayoutError::AccountedData {
                slots,
                capacity,
                tally,
            });
        }
        Ok(Self {
            slots,
            capacity: public.capacity(),
            data_offset: offset,
            kind: marker::PhantomData,
        })
    }
}

impl<K: crate::buffer::raw::Backing> Shape<K> {
    pub(in crate::buffer::pool::owners) fn from_ptr<S>(core: owners::raw::Ptr<K, S>) -> Self {
        Self {
            slots: core.slots() as u32,
            capacity: core.capacity(),
            data_offset: core.data_offset(),
            kind: marker::PhantomData,
        }
    }
}

impl<K> Shape<K> {
    pub(in crate::buffer::pool::owners) const fn slots(&self) -> u32 {
        self.slots
    }

    pub(in crate::buffer::pool::owners) const fn capacity(&self) -> num::NonZero<u32> {
        self.capacity
    }

    pub(in crate::buffer::pool::owners) const fn data_offset(&self) -> num::NonZero<usize> {
        self.data_offset
    }
}

impl<K> Clone for Shape<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for Shape<K> {}

const _: () = {
    let count = u32::MAX as u128;
    let rooted = size_of::<owners::Header>() as u128
        + count * size_of::<owners::raw::Slot<owners::Resident<'_>>>() as u128
        + size_of::<owners::Accounts>() as u128;
    let items = count * size_of::<owners::Account>() as u128;
    assert!(rooted <= alloc::raw::Layout::<owners::Header>::MAX);
    assert!(items <= alloc::raw::Layout::<owners::Account>::MAX);
    assert!(rooted + items <= alloc::raw::Layout::<owners::Header>::MAX);
    assert!(size_of::<Shape<owners::Plain>>() == 16);
    assert!(size_of::<Option<Shape<owners::Plain>>>() == 16);
    assert!(size_of::<Shape<owners::Resident<'static>>>() == 16);
};
