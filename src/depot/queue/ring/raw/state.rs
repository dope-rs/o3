use std::mem;

use crate::{
    base::num,
    depot::{capacity, queue::ring},
};

/// Exact-capacity ring position and occupancy.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct State<W> {
    pub(super) head: W,
    pub(super) len: W,
}

impl State<u32> {
    pub(in crate::depot::queue::ring) const fn count(self) -> capacity::Count {
        capacity::Count::new(self.len)
    }

    fn push<const FRONT: bool>(&mut self, capacity: capacity::Count) -> usize {
        let index = if FRONT {
            let head = self.head;
            self.head = if head == 0 { capacity.raw() } else { head } - 1;
            self.head()
        } else {
            self.position(capacity.get(), self.len())
        };
        self.len += 1;
        index
    }

    pub(super) fn pop_front(&mut self, capacity: capacity::Count) -> usize {
        let index = self.head;
        let next = index + 1;
        self.head = if next == capacity.raw() { 0 } else { next };
        self.len -= 1;
        index as usize
    }

    // SAFETY: self owns an initialized front. The destination tail is that slot or a vacancy.
    pub(super) unsafe fn transfer<T>(&mut self, to: &mut Self, storage: &ring::Storage<T>) {
        if to.is_empty() {
            to.head = self.head;
        }
        let capacity = *storage.extent();
        let src = self.pop_front(capacity);
        let dst = to.push::<false>(capacity);
        if src != dst {
            unsafe { super::at(storage, src).copy_to_nonoverlapping(super::at(storage, dst), 1) };
        }
    }
}

pub(super) struct Space<'a, T, S>(
    pub(super) &'a ring::Storage<T, S>,
    pub(super) &'a mut State<u32>,
);

impl<T, S> Space<'_, T, S> {
    pub(super) fn write<const FRONT: bool>(self, value: T) {
        let Self(storage, state) = self;
        let index = state.push::<FRONT>(*storage.extent());
        unsafe { super::at(storage, index).write(value) };
    }
}

impl<W: num::raw::Word> State<W> {
    pub(crate) const EMPTY: Self = Self {
        head: W::ZERO,
        len: W::ZERO,
    };

    pub(crate) fn head(self) -> usize {
        self.head.offset()
    }

    pub(crate) fn len(self) -> usize {
        self.len.offset()
    }

    pub(crate) fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub(crate) fn position(self, capacity: usize, offset: usize) -> usize {
        let suffix = capacity - self.head();
        if offset < suffix {
            self.head() + offset
        } else {
            offset - suffix
        }
    }
}

impl State<usize> {
    /// Claims one complete suffix and returns its two physical runs.
    pub(crate) fn extend(&mut self, capacity: usize, len: usize) -> (usize, [usize; 2]) {
        let tail = self.position(capacity, self.len);
        self.len += len;
        ring::raw::runs(tail, capacity, len)
    }

    /// Releases a complete prefix and resets an empty ring's origin.
    pub(crate) fn consume(&mut self, capacity: usize, len: usize) {
        self.len -= len;
        self.head = if self.len == 0 {
            0
        } else {
            self.position(capacity, len)
        };
    }
}

const _: () = {
    assert!(mem::size_of::<State<u32>>() == mem::size_of::<u64>());
    assert!(mem::size_of::<State<usize>>() == 2 * mem::size_of::<usize>());
};
