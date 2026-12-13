use std::{iter, mem};

use crate::depot::arena::linked;

/// Immutable forward traversal retaining the linked store lifetime.
///
/// The traversal also retains the borrow of its exact topology owner.
pub struct Iter<'a, T, Tag = ()> {
    store: &'a linked::raw::Store<T>,
    current: linked::raw::Index<Tag>,
}

impl<'a, T, Tag> Iter<'a, T, Tag> {
    pub fn next_entry(&mut self) -> Option<(linked::raw::Index<Tag>, &'a T)> {
        let index = self.current;
        // SAFETY: admission retains the live, immutable partition for the whole borrow.
        let node = unsafe { self.store.slot(index.get()?) };
        let value = unsafe { node.value() };
        self.current = node.next();
        Some((index, value))
    }

    /// # Safety
    /// Reachable nodes form one acyclic live partition of `store`; values remain
    /// shared and initialized and links unchanged for `'a`, even if the store outlives it.
    pub(crate) unsafe fn new(
        store: &'a linked::raw::Store<T>,
        current: linked::raw::Index<Tag>,
    ) -> Self {
        Self { store, current }
    }
}

impl<'a, T: 'a, Tag> Iterator for Iter<'a, T, Tag> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        Some(self.next_entry()?.1)
    }
}

impl<T, Tag> iter::FusedIterator for Iter<'_, T, Tag> {}

impl<T, Tag> Clone for Iter<'_, T, Tag> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, Tag> Copy for Iter<'_, T, Tag> {}

const _: () = assert!(mem::size_of::<Iter<'static, u64, ()>>() == 2 * mem::size_of::<usize>());
