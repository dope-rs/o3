//! Compact head state over external linked slots.

use std::{cell, mem};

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

/// Interior-mutable head of a forward chain stored in external slots.
#[repr(transparent)]
pub struct Cell<L: crate::depot::raw::Link = u32>(pub(in crate::depot) cell::Cell<L>);

/// Owner-bound proof of one present exclusive head.
#[must_use = "a present head must be consumed or left linked"]
pub struct Front<'a, L: crate::depot::raw::Link = u32> {
    pub(in crate::depot) owner: &'a Cell<L>,
    present: L::Item,
}

impl<L: crate::depot::raw::Link> Front<'_, L> {
    pub fn item(&self) -> L::Item {
        self.present
    }
}

impl<L: crate::depot::raw::Link> Cell<L> {
    pub const fn new(first: L) -> Self {
        Self(cell::Cell::new(first))
    }

    pub fn raw(&self) -> L {
        self.0.get()
    }

    pub fn front(&self) -> Option<Front<'_, L>> {
        let present = self.raw().item()?;
        Some(Front {
            owner: self,
            present,
        })
    }
}

const _: () = {
    assert!(mem::size_of::<Cell>() == mem::size_of::<u32>());
    assert!(mem::size_of::<Cell<u16>>() == mem::size_of::<u16>());
    assert!(mem::size_of::<Front<'static>>() == 2 * mem::size_of::<usize>());
};
