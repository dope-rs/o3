//! Compact head state over external linked slots.

use std::mem;

use crate::depot::arena::linked;

/// Compact head for one externally stored linked list.
#[repr(transparent)]
pub struct List<Tag = ()> {
    pub(in crate::depot::arena::linked) head: linked::raw::Index<Tag>,
}

impl<Tag> Default for List<Tag> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Tag> List<Tag> {
    pub(in crate::depot) const fn first(&self) -> linked::raw::Index<Tag> {
        self.head
    }

    pub const fn new() -> Self {
        Self {
            head: linked::raw::Index::NONE,
        }
    }
}

const _: () = assert!(mem::size_of::<List>() == mem::size_of::<u32>());
