use std::{cell::Cell, mem::MaybeUninit, ops::ControlFlow, ptr};

use crate::{
    alloc::{self, tail},
    depot::{
        arena::pool::{self, recycle::Header},
        capacity,
    },
};

/// Fixed initialized storage; leases return slots without changing their contents.
#[repr(transparent)]
pub struct Store<T> {
    block: tail::raw::Block<Header<T>, pool::raw::Entry<T>, capacity::Count>,
}

impl<T> Store<T> {
    pub fn try_new(capacity: capacity::Count) -> Result<Self, alloc::Error>
    where
        T: Default,
    {
        let mut fill = tail::Plan::try_new(capacity)?
            .try_allocate()?
            .fill(Header {
                free: Cell::new(ptr::null_mut()),
                first: ptr::null_mut(),
                unissued_end: Cell::new(ptr::null_mut()),
            });
        let mut block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => vacant.insert(pool::raw::Entry {
                    value: T::default(),
                    state: Cell::new(MaybeUninit::uninit()),
                }),
                ControlFlow::Break(block) => break block,
            };
        };
        let (header, entries) = block.parts_mut();
        let range = entries.as_mut_ptr_range();
        header.first = range.start;
        header.unissued_end.set(range.end);
        Ok(Self { block })
    }

    pub fn vacancies(&self) -> &Header<T> {
        tail::raw::View::new(&self.block).header()
    }

    pub fn take(&self) -> Option<pool::raw::Unique<'_, T>> {
        self.vacancies().take()
    }
}
