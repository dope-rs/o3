use std::mem;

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

impl<T, H: Handle<T>> Chain<T, H> {
    pub fn clear(&mut self) {
        let key = mem::replace(&mut self.key, Key::EMPTY);
        Self::release(&self.handle, &key, |_| {});
    }

    pub(in crate::buffer::segments::chain) fn release(
        handle: &H,
        key: &Key,
        mut before: impl FnMut(&NonEmpty<T>),
    ) {
        let index = match key.state() {
            None => return,
            Some(Occupied::Single(index)) => {
                // SAFETY: this detached key retains its exact initialized node.
                let owner = unsafe { handles::nodes(handle).detached(index) };
                before(owner.get());
                return;
            }
            Some(Occupied::Multi(index)) => index,
        };
        // SAFETY: this detached multi key exclusively owns the selected descriptor.
        unsafe { Self::release_many(handle, index, before) };
    }

    /// # Safety
    /// This detached multi key exclusively owns the descriptor and its entire node partition.
    pub(in crate::buffer::segments::chain) unsafe fn release_many(
        handle: &H,
        index: slots::Index,
        before: impl FnMut(&NonEmpty<T>),
    ) -> usize {
        let descs = handles::descriptors(handle);
        // SAFETY: the transferred key owns this exact descriptor.
        let (desc, retired) = unsafe { descs.detached(index) }.take();
        // SAFETY: the descriptor owns this exact tracked node-store partition.
        unsafe { desc.links.clear(handles::nodes(handle), before) };
        drop(retired);
        desc.totals.resident
    }
}

impl<T, H: Handle<T>> Drop for Chain<T, H> {
    fn drop(&mut self) {
        Self::release(&self.handle, &self.key, |_| {});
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
