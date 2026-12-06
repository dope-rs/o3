use std::{cell::Cell, mem::ManuallyDrop, ptr};

use crate::{
    alloc::{self, tail},
    depot::{
        arena::pool::{self, recycle::Header, shared::Resident},
        capacity,
    },
};

/// Fixed initialized storage; leases return slots without changing their contents.
#[repr(transparent)]
pub struct Store<T, C = ()> {
    block: tail::raw::Block<Header<T, C>, pool::raw::Entry<T, C>, capacity::Count>,
}

impl<T, C> Store<T, C> {
    pub(in crate::depot::arena::pool::recycle) fn try_with(
        capacity: capacity::Count,
        context: C,
        mut init: impl FnMut() -> T,
    ) -> Result<Self, alloc::Error> {
        let mut block = tail::Plan::try_new(capacity)?.try_allocate()?.init(Header {
            free: Cell::new(ptr::null_mut()),
            context: ManuallyDrop::new(context),
        });
        let (header, entries) = block.parts_mut();
        let mut free: *mut pool::raw::Entry<T, C> = ptr::null_mut();
        for slot in entries {
            let entry: *mut pool::raw::Entry<T, C> = slot.as_mut_ptr();
            // SAFETY: both fields are written into this unique slot before publication.
            unsafe {
                (&raw mut (*entry).value).write(init());
                (&raw mut (*entry).state).write(Cell::new(free.cast()));
            }
            free = entry;
        }
        header.free.set(free);
        // SAFETY: every admitted slot now contains one initialized entry.
        Ok(Self {
            block: unsafe { block.assume_init() },
        })
    }

    pub fn vacancies(&self) -> &Header<T, C> {
        tail::raw::View::new(&self.block).header()
    }
}

impl<T, C> Drop for Store<T, C> {
    fn drop(&mut self) {
        // SAFETY: this owner drops its initialized context once, before the block drops its entries.
        unsafe { ManuallyDrop::drop(&mut self.block.header_mut().context) };
    }
}

impl<T> Store<T> {
    pub fn try_new(capacity: capacity::Count) -> Result<Self, alloc::Error>
    where
        T: Default,
    {
        Self::try_with(capacity, (), T::default)
    }

    /// Visits every index in `0..capacity` exactly once in order before publishing slots.
    pub fn try_from_fn(
        capacity: capacity::Count,
        mut init: impl FnMut(u32) -> T,
    ) -> Result<Self, alloc::Error> {
        let mut index = 0;
        Self::try_with(capacity, (), || {
            let value = init(index);
            index += 1;
            value
        })
    }

    pub fn take(&self) -> Option<pool::raw::Unique<'_, T>> {
        self.vacancies().take()
    }
}

impl<T> Store<Resident<T>> {
    pub fn vacancy(&self) -> Option<pool::raw::Vacant<'_, Resident<T>>> {
        self.vacancies().vacancy()
    }
}
