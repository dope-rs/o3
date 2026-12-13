use std::{cell::Cell, mem::MaybeUninit, ops::ControlFlow, ptr};

use crate::{
    alloc::{self, tail},
    depot::{
        arena::pool::{self, recycle::Header},
        capacity,
    },
};

type Block<T, C> = tail::raw::Block<pool::raw::Root<T, C>, pool::raw::Entry<T>, capacity::Count>;

/// Fixed initialized storage; leases return slots without changing their contents.
#[repr(transparent)]
pub struct Store<T> {
    block: Block<T, ()>,
}

impl<T> Store<T> {
    pub fn try_new(capacity: capacity::Count) -> Result<Self, alloc::Error>
    where
        T: Default,
    {
        Ok(Self {
            block: Self::try_block(capacity, ())?,
        })
    }

    pub(in crate::depot::arena::pool) fn try_block<C>(
        capacity: capacity::Count,
        claims: C,
    ) -> Result<Block<T, C>, alloc::Error>
    where
        T: Default,
    {
        let slots = Header {
            free: Cell::new(ptr::null_mut()),
            first: ptr::null_mut(),
            unissued_end: Cell::new(ptr::null_mut()),
        };
        let mut fill = tail::Plan::try_new(capacity)?
            .try_allocate()?
            .fill(pool::raw::Root(slots, claims));
        let mut block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => vacant.insert(pool::raw::Entry {
                    value: T::default(),
                    state: Cell::new(MaybeUninit::uninit()),
                }),
                ControlFlow::Break(block) => break block,
            };
        };
        let (pool::raw::Root(header, _), entries) = block.parts_mut();
        let range = entries.as_mut_ptr_range();
        header.first = range.start;
        header.unissued_end.set(range.end);
        Ok(block)
    }

    pub fn vacancies(&self) -> &Header<T> {
        &tail::raw::View::new(&self.block).header().0
    }

    pub fn take(&self) -> Option<pool::raw::Unique<'_, T>> {
        self.vacancies().take()
    }
}
