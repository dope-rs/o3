use std::{mem, num::NonZero};

use crate::depot::{
    self,
    queue::{
        links,
        tagged::{self, entry},
    },
};

mod edges;

/// A node's private compact membership; arbitrary words cannot be written.
#[repr(transparent)]
pub struct Hook(links::Hook);

impl Hook {
    pub const fn new(index: links::Index) -> Self {
        Self(links::Hook::new(index))
    }

    /// # Safety
    /// This hook is linked to this endpoint. Every other successor is an
    /// initialized node in the same frozen owner.
    pub unsafe fn next_in(&self, endpoint: NonZero<u32>) -> Option<links::Index> {
        let next = self.0.next.get();
        if next == endpoint.get() {
            None
        } else {
            // SAFETY: the non-endpoint link retains this lane's initialized successor.
            Some(unsafe { links::Index::new_raw(next) })
        }
    }

    /// # Safety
    /// This hook is the front of a run ending at this endpoint in this exclusive store.
    pub(in crate::depot::queue) unsafe fn shift<S: depot::raw::TagStore>(
        &self,
        store: &S,
        endpoint: NonZero<u32>,
    ) -> Option<links::Index> {
        let next = unsafe { self.next_in(endpoint) }?;
        unsafe { store.hook(next) }.0.previous.set(endpoint.get());
        Some(next)
    }

    pub(in crate::depot) fn adjacent<const BACK: bool>(
        &self,
        lanes: usize,
    ) -> Option<links::Index> {
        let word = if BACK {
            self.0.previous.get()
        } else {
            self.0.next.get()
        };
        if (u32::MAX - word) as usize >= lanes {
            links::Index::decode(word)
        } else {
            None
        }
    }

    pub fn is_linked(&self, index: links::Index) -> bool {
        index.is_linked(&self.0)
    }

    /// Classifies the original detached node without issuing another owner.
    pub fn check<C>(&self, index: links::Index) -> Result<(), entry::Error<C>> {
        let previous = self.0.previous.get();
        if previous != index.raw() {
            return Err(entry::Error::Linked {
                index,
                previous,
                next: self.0.next.get(),
            });
        }
        Ok(())
    }

    /// # Safety
    /// This exact root retains the endpoint and this initialized, detached hook
    /// at index. Its exclusive owner admits mutation of the reciprocal edges.
    pub unsafe fn push<const FRONT: bool, S: depot::raw::TagStore>(
        &self,
        store: &S,
        endpoint: NonZero<u32>,
        index: links::Index,
    ) {
        unsafe { self.link::<FRONT, _>(store, endpoint, index, &[]) };
    }

    /// # Safety
    /// The first hook and the remaining indices are distinct initialized
    /// vacancies in this exact store. The endpoint retains the destination.
    pub(in crate::depot::queue) unsafe fn link<const FRONT: bool, S: depot::raw::TagStore>(
        &self,
        store: &S,
        endpoint: NonZero<u32>,
        first: links::Index,
        rest: &[links::Index],
    ) -> links::Index {
        let (mut last, mut hook) = (first, &self.0);
        for &index in rest {
            let next = unsafe { &store.hook(index).0 };
            hook.next.set(index.raw());
            next.previous.set(last.raw());
            (last, hook) = (index, next);
        }
        let head = unsafe { edges::head(store, links::Index::from_tag(endpoint)) };
        let adjacent = tagged::raw::Head::adjacent::<FRONT>(head)
            .map(|index| (index, unsafe { &store.hook(index).0 }));
        unsafe {
            links::Hook::splice::<FRONT, _>(
                head,
                (first, &self.0.previous),
                (last, &hook.next),
                endpoint.get(),
                adjacent,
            );
        }
        last
    }

    /// # Safety
    /// This hook is linked at index in this exclusively held root.
    /// Its reciprocal edges and endpoint domain remain unchanged.
    pub unsafe fn unlink<S: depot::raw::TagStore>(&self, store: &S, index: links::Index) {
        unsafe { self.detach(store, index) }.idle();
    }

    pub(in crate::depot::queue) unsafe fn detach<S: depot::raw::TagStore>(
        &self,
        store: &S,
        index: links::Index,
    ) -> links::raw::Detached<'_> {
        unsafe {
            self.bypass(store);
            links::raw::Detached::new(&self.0, index)
        }
    }

    /// # Safety
    /// This hook is linked in the exclusive store. Its owner must replace
    /// its link words before exposing the detached slot.
    pub(in crate::depot) unsafe fn bypass<S: depot::raw::TagStore>(&self, store: &S) {
        let previous = unsafe { edges::resolve(self.0.previous.get(), store) };
        unsafe { edges::detach(store, previous, self.0.next.get()) };
    }

    /// # Safety
    /// This initialized hook is the endpoint's front in this exclusive root.
    pub unsafe fn unlink_front<S: depot::raw::TagStore>(
        &self,
        store: &S,
        endpoint: NonZero<u32>,
        index: links::Index,
    ) {
        let head = unsafe { edges::head(store, links::Index::from_tag(endpoint)) };
        // SAFETY: this retained hook is the exact head's initialized front.
        unsafe { self.unlink_head(store, endpoint, head, index) };
    }

    /// # Safety
    /// This exact head owns this initialized front in the same exclusive root.
    pub(in crate::depot::queue) unsafe fn unlink_head<S: depot::raw::TagStore>(
        &self,
        store: &S,
        endpoint: NonZero<u32>,
        head: &S::Head,
        index: links::Index,
    ) {
        let previous = links::Neighbor::Head(endpoint.get(), head);
        unsafe {
            edges::detach(store, previous, self.0.next.get());
            links::raw::Detached::new(&self.0, index).idle();
        }
    }
}

impl depot::raw::IndexedHook for Hook {
    type Head = links::raw::Chain;
    type Chain = ();

    fn from_hook(hook: links::Hook) -> Self {
        Self(hook)
    }

    fn is_linked(&self, index: links::Index) -> bool {
        Hook::is_linked(self, index)
    }

    fn next(&self) -> u32 {
        self.0.next.get()
    }
}

const _: () = assert!(mem::size_of::<Hook>() == 2 * mem::size_of::<u32>());
