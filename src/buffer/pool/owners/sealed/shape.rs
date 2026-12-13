use std::{alloc::Layout, marker, num};

use crate::{
    alloc,
    buffer::{pool, pool::owners},
};

/// Immutable geometry admitted for one exact backing kind.
#[repr(C)]
pub(in crate::buffer) struct Shape<K> {
    layout: pool::Layout,
    data_offset: num::NonZero<usize>,
    kind: marker::PhantomData<K>,
}

impl<L: Into<pool::Layout>> Shape<owners::Plain<L>> {
    pub(in crate::buffer::pool::owners) fn new(logical: L) -> Self {
        let layout = logical.into();
        Self {
            layout,
            data_offset: pool::Layout::offset::<owners::Plain>(layout.slots()),
            kind: marker::PhantomData,
        }
    }
}

impl Shape<owners::Resident<'_>> {
    pub(in crate::buffer::pool::owners) fn try_new(
        logical: pool::Tally,
    ) -> Result<Self, pool::LayoutError> {
        let (layout, tally) = logical.into_parts();
        let cells = pool::Layout::offset::<owners::Resident<'_>>(layout.slots());
        let accounts =
            size_of::<owners::Accounts>() + tally as usize * size_of::<owners::Account>();
        let offset = cells.saturating_add(accounts);
        let max = alloc::raw::Layout::<owners::Header>::MAX;
        if offset.get() as u128 + layout.bytes() as u128 > max {
            return Err(pool::LayoutError::ChargedData {
                slots: layout.slots(),
                capacity: layout.capacity().get(),
                tally,
            });
        }
        Ok(Self {
            layout,
            data_offset: offset,
            kind: marker::PhantomData,
        })
    }
}

impl<K: crate::buffer::raw::Backing> Shape<K> {
    pub(in crate::buffer::pool::owners) fn layout(&self) -> Layout {
        let bytes = self.slots() as usize * self.capacity().get() as usize;
        let align = num::NonZero::<usize>::MIN.saturating_add(align_of::<owners::Header>() - 1);
        let end = self.data_offset().get() + bytes;
        unsafe { alloc::raw::Layout::<u8>::at(0, end, align) }.pad_to_align()
    }

    pub(in crate::buffer::pool) const fn slots(&self) -> u32 {
        match K::SLOTS {
            Some(slots) => slots,
            None => self.layout.slots(),
        }
    }

    pub(in crate::buffer::pool) const fn capacity(&self) -> num::NonZero<u32> {
        match K::CAPACITY {
            Some(capacity) => capacity,
            None => self.layout.capacity(),
        }
    }

    pub(in crate::buffer::pool::owners) const fn data_offset(&self) -> num::NonZero<usize> {
        match K::SLOTS {
            Some(slots) => pool::Layout::offset::<K>(slots),
            None => self.data_offset,
        }
    }
}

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
