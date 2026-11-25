use crate::{
    buffer,
    buffer::{
        segments,
        segments::{
            Chain, Handle, Key,
            chain::{view, view::iter::Iter},
            handles::{self, Occupied},
        },
        storage::NonEmpty,
    },
    depot::arena::linked::{self, slots},
};

pub(super) type OwnerSlot<'a, T> = slots::Live<NonEmpty<T>, &'a slots::Store<NonEmpty<T>>>;

pub(super) enum Retiring<'a, T> {
    One(OwnerSlot<'a, T>),
    Many(
        slots::Drain<'a, NonEmpty<T>>,
        slots::Live<handles::Descriptor, &'a slots::Store<handles::Descriptor>>,
    ),
}

impl<T> Chain<T> {
    /// # Safety
    /// All nodes and the descriptor have already been transferred or reclaimed.
    pub(super) unsafe fn release_empty(self) {
        let empty = std::mem::ManuallyDrop::new(self);
        // SAFETY: only the pool edge remains to release. The key and marker own no storage.
        drop(unsafe { std::ptr::read(&empty.handle) });
    }
}

impl<T, H: Handle<T>> Chain<T, H> {
    /// # Safety
    /// This chain exclusively owns the single node named by its decoded key.
    pub(super) unsafe fn unlink_one(&mut self, index: slots::Index) -> OwnerSlot<'_, T> {
        self.key = Key::EMPTY;
        unsafe { handles::nodes(&self.handle).detached(index) }
    }

    pub fn clear(&mut self) {
        if let Some(key) = self.key.state() {
            // SAFETY: this is the unchanged key of the exclusively borrowed chain.
            drop(unsafe { self.detach(key) });
        }
    }

    /// # Safety
    /// The decoded key belongs to this unchanged chain. Its nodes retire before its descriptor.
    #[inline]
    pub(super) unsafe fn detach(&mut self, key: Occupied) -> Retiring<'_, T> {
        match key {
            Occupied::Single(index) => Retiring::One(unsafe { self.unlink_one(index) }),
            Occupied::Multi(index) => {
                // SAFETY: the key transferred this descriptor and its complete partition.
                self.key = Key::EMPTY;
                let slot = unsafe { handles::descriptors(&self.handle).detached(index) };
                let nodes = unsafe {
                    slots::Drain::new(handles::nodes(&self.handle), slot.get().links.head_raw())
                };
                Retiring::Many(nodes, slot)
            }
        }
    }
}

impl<T, H: Handle<T>> Drop for Chain<T, H> {
    fn drop(&mut self) {
        self.clear();
    }
}

impl<T: buffer::raw::Segment, H: Handle<T>> Chain<T, H> {
    pub(in crate::buffer::segments) fn state(&self) -> Option<view::Occupied<'_, T>> {
        if self.key.is_empty() {
            return None;
        }
        // SAFETY: this unchanged owner has a nonempty key.
        Some(unsafe { self.occupied() })
    }

    /// # Safety
    /// This unchanged sequence owns a nonempty chain.
    pub(in crate::buffer::segments) unsafe fn occupied(&self) -> view::Occupied<'_, T> {
        // SAFETY: the caller's nonempty owner proof excludes the empty key.
        unsafe { self.occupied_at(&self.key.occupied()) }
    }

    /// # Safety
    /// The decoded key belongs to this unchanged sequence.
    pub(super) unsafe fn occupied_at(&self, key: &Occupied) -> view::Occupied<'_, T> {
        match *key {
            Occupied::Single(index) => {
                // SAFETY: this shared owner retains its exact initialized single node.
                let node = unsafe { handles::nodes(&self.handle).value(index) };
                view::Occupied::Single(index, node)
            }
            Occupied::Multi(index) => {
                // SAFETY: this shared owner retains its exact initialized descriptor.
                let desc = unsafe { handles::descriptors(&self.handle).value(index) };
                view::Occupied::Multi(desc)
            }
        }
    }
    /// # Safety
    /// The decoded key belongs to this unchanged sequence.
    pub(super) unsafe fn totals_at(
        &self,
        key: Option<&Occupied>,
    ) -> (segments::Count, usize, usize) {
        match key {
            Some(key) => {
                let state = unsafe { self.occupied_at(key) };
                (state.count(), state.len(), state.resident())
            }
            None => (segments::Count::EMPTY, 0, 0),
        }
    }

    pub fn len(&self) -> usize {
        self.state().map_or(0, |state| state.len())
    }

    pub fn is_empty(&self) -> bool {
        self.key.is_empty()
    }

    pub fn count(&self) -> segments::Count {
        self.state()
            .map_or(segments::Count::EMPTY, |state| state.count())
    }

    pub fn resident(&self) -> usize {
        self.state().map_or(0, |state| state.resident())
    }

    pub fn segments(&self) -> Iter<'_, T> {
        let (head, left) = match self.state() {
            Some(state) => (state.head(), state.count()),
            None => (slots::Index::NONE, segments::Count::EMPTY),
        };
        // SAFETY: this sequence borrow retains the exact immutable live chain.
        let cursor = unsafe { linked::Iter::new(handles::nodes(&self.handle), head) };
        Iter::new(cursor, left)
    }

    pub fn contiguous(&self) -> Option<&[u8]> {
        match self.state() {
            None => Some(&[]),
            Some(view::Occupied::Single(_, item)) => Some(item.as_ref()),
            Some(view::Occupied::Multi(_)) => None,
        }
    }

    pub(in crate::buffer::segments) fn is_same(&self, other: &Self) -> bool {
        self.handle.is_same(&other.handle)
    }
}
