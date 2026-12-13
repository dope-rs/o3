use std::cell;

use crate::{alloc, depot::queue::links};

/// One allocation-free head-only indexed list.
#[derive(Debug)]
#[repr(transparent)]
pub struct List(cell::Cell<u32>);

impl Default for List {
    fn default() -> Self {
        Self::new()
    }
}

impl alloc::Blank for List {
    const BLANK: Self = Self::new();
}

impl List {
    pub const fn new() -> Self {
        Self(cell::Cell::new(links::Index::END))
    }

    pub fn is_empty(&self) -> bool {
        self.0.get() == links::Index::END
    }

    pub(super) fn is_first(&self, index: links::Index) -> bool {
        self.0.get() == index.raw()
    }

    pub(in crate::depot) fn first(&self) -> Option<links::Index> {
        links::Index::decode(self.0.get())
    }

    /// # Safety
    /// This exact list retains its initialized non-sentinel head.
    pub unsafe fn front_key(&self) -> links::Index {
        unsafe { links::Index::new_raw(self.0.get()) }
    }

    pub(in crate::depot) fn set(&self, index: Option<links::Index>) {
        self.0.set(links::Index::encode(index));
    }
}

const _: () = assert!(std::mem::size_of::<List>() == std::mem::size_of::<u32>());
