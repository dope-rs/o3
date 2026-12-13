use crate::{buffer::segments, depot::arena::linked, mem};
use std::{mem::ManuallyDrop, ptr};

#[derive(Debug)]
pub(in crate::buffer::segments::raw) struct Held<T, L = ()> {
    pub(in crate::buffer::segments::raw) root: mem::raw::Owner<segments::raw::Header<T, L>>,
    pub(in crate::buffer::segments::raw) key: segments::raw::Live,
}

impl<T, L> Held<T, L> {
    pub(in crate::buffer::segments::raw) fn front(&mut self) -> super::Head<'_, T, L> {
        let root = &*self.root;
        let (head, row) = match self.key.decode() {
            segments::raw::Occupied::Single(index) => (index, None),
            segments::raw::Occupied::Multi(index) => {
                let mut row = super::Row {
                    claim: Claim(&root.rows, index),
                    node: unsafe { root.rows.slot(index.raw()) },
                };
                (row.get_mut().links.head_raw(), Some(row))
            }
        };
        super::Head {
            row,
            member: Claim(&root.nodes, head),
        }
    }

    pub(in crate::buffer::segments::raw) fn nodes(&self) -> linked::Iter<'_, T> {
        Walk(&self.root.nodes, segments::raw::Bound::from(self).head()).iter()
    }

    pub(in crate::buffer::segments::raw) unsafe fn replace<S>(
        root: mem::raw::Owner<segments::raw::Header<T, L>>,
        value: S,
        slot: &mut S,
    ) {
        unsafe { ptr::write(slot, value) };
        drop(root);
    }

    pub(in crate::buffer::segments::raw) fn into_parts(
        self,
    ) -> (
        mem::raw::Owner<segments::raw::Header<T, L>>,
        segments::raw::Live,
    ) {
        let held = ManuallyDrop::new(self);
        unsafe { (ptr::read(&held.root), ptr::read(&held.key)) }
    }
}

impl<T, L> Drop for Held<T, L> {
    fn drop(&mut self) {
        unsafe { self.key.decode().clear(&*self.root) };
    }
}

pub(in crate::buffer::segments::raw) struct Walk<'a, T>(
    pub(in crate::buffer::segments::raw) &'a linked::raw::Store<T>,
    pub(in crate::buffer::segments::raw) linked::raw::Index,
);

impl<'a, T> Walk<'a, T> {
    pub(in crate::buffer::segments::raw) fn iter(self) -> linked::Iter<'a, T> {
        unsafe { linked::Iter::new(self.0, self.1) }
    }

    pub(in crate::buffer::segments::raw) fn address(self) -> *const () {
        match self.1.get() {
            Some(index) => self
                .0
                .pointer()
                .as_ptr()
                .wrapping_add(index as usize)
                .cast(),
            None => ptr::null(),
        }
    }
}

pub(in crate::buffer::segments::raw) struct Detached<'a, T>(
    pub(in crate::buffer::segments::raw) &'a linked::raw::Store<T>,
    pub(in crate::buffer::segments::raw) linked::raw::Index,
);

impl<'a, T> Detached<'a, T> {
    pub(in crate::buffer::segments::raw) fn drain(self) -> linked::raw::Drain<'a, T> {
        unsafe { linked::raw::Drain::new(self.0, self.1) }
    }
}

pub(in crate::buffer::segments::raw) struct Claim<'a, T>(
    pub(in crate::buffer::segments::raw) &'a linked::raw::Store<T>,
    pub(in crate::buffer::segments::raw) linked::raw::Index,
);

impl<'a, T> Claim<'a, T> {
    pub(in crate::buffer::segments::raw) fn borrow(self) -> &'a mut T {
        unsafe { &mut *self.0.value_ptr(self.1) }
    }

    pub(in crate::buffer::segments::raw) fn get_mut(&mut self) -> &mut T {
        Claim(self.0, self.1).borrow()
    }

    pub(in crate::buffer::segments::raw) fn live(
        self,
    ) -> linked::raw::Live<T, &'a linked::raw::Store<T>> {
        unsafe { linked::raw::Live::detached(self.0, self.1) }
    }

    pub(in crate::buffer::segments::raw) fn next(&self) -> linked::raw::Index {
        unsafe { self.0.next(self.1) }
    }

    pub(in crate::buffer::segments::raw) fn successor<L>(
        &self,
        row: &segments::raw::Descriptor<L>,
    ) -> Option<linked::raw::Index> {
        if row.totals.nodes.get() == 2 {
            return None;
        }
        Some(self.next())
    }

    pub(in crate::buffer::segments::raw) fn take(self) -> T {
        unsafe { self.0.take::<_, true>(self.1) }
    }
}
