use crate::depot::queue::indexed::{Membership, exact::Admission};
use crate::depot::{
    map,
    queue::{
        indexed::fifo::{self, store},
        links,
    },
};

/// One admitted identity retaining exclusive access to its original FIFO.
#[must_use]
pub struct Entry<'a, T: Copy + Eq, I: crate::depot::raw::Compact = u32> {
    pub(in crate::depot::queue) owner: &'a mut fifo::List<T, I>,
    pub(in crate::depot::queue) index: links::Index,
}

impl<'a, T: Copy + Eq, I: crate::depot::raw::Compact> Entry<'a, T, I> {
    pub fn index(&self) -> I {
        // SAFETY: the FIFO admitted this index against the original compact identity domain.
        unsafe { I::from_raw(self.index.raw()) }
    }

    /// Projects an admitted node with the complete joint source still borrowed.
    pub fn from_source<C>(source: Admission<'a, T, I, C>) -> (Self, C) {
        let ((owner, context), index) = source.into_inner();
        // SAFETY: this source retains the represented physical index, strictly below the sentinel.
        let index = unsafe { links::Index::new_raw(index.into_raw()) };
        (Self { owner, index }, context)
    }

    fn plane(&mut self) -> Membership<'_, T, (), 1, 0> {
        // SAFETY: this original exclusive loan retains the physical row and its current membership.
        unsafe { store::Entry::at(&self.owner.store, self.index).classify() }
    }

    pub fn schedule<const KEEP_EQUAL: bool>(&mut self, value: T) {
        match self.plane() {
            map::Entry::Occupied(plane) => {
                if KEEP_EQUAL {
                    let previous = *plane.get();
                    if previous == value {
                        return;
                    }
                }
                plane.replace_back(value);
            }
            map::Entry::Vacant(plane) => plane.push_back(value),
        }
    }

    pub fn unlink(&mut self, expected: T) {
        if let map::Entry::Occupied(plane) = self.plane() {
            let previous = *plane.get();
            if previous == expected {
                plane.clear();
            }
        }
    }
}
