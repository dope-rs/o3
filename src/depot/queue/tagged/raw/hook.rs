use std::{cell, mem, num::NonZero};

use crate::depot::{
    self,
    queue::{
        links,
        tagged::{self, entry},
    },
};

/// A node's private compact membership; arbitrary words cannot be written.
#[repr(C)]
pub struct Hook {
    previous: cell::Cell<u32>,
    next: cell::Cell<u32>,
}

impl Hook {
    fn parts(&self) -> depot::raw::EndpointHook<'_> {
        depot::raw::EndpointHook {
            previous: &self.previous,
            next: &self.next,
        }
    }

    pub const fn new(index: links::Index) -> Self {
        Self {
            previous: cell::Cell::new(index.raw()),
            next: cell::Cell::new(links::Index::END),
        }
    }

    /// # Safety
    /// This hook is linked to this endpoint. Every other successor is an
    /// initialized node in the same frozen owner.
    pub unsafe fn next_in(&self, endpoint: NonZero<u32>) -> Option<links::Index> {
        let next = self.next.get();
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
        unsafe { store.hook(next) }.previous.set(endpoint.get());
        Some(next)
    }

    pub fn is_linked(&self, index: links::Index) -> bool {
        self.previous.get() != index.raw()
    }

    /// Classifies the original detached node without issuing another owner.
    pub fn check<C>(&self, index: links::Index) -> Result<(), entry::Error<C>> {
        let previous = self.previous.get();
        if previous != index.raw() {
            return Err(entry::Error::Linked {
                index,
                previous,
                next: self.next.get(),
            });
        }
        Ok(())
    }

    /// # Safety
    /// This exact root retains the endpoint and this initialized, detached hook
    /// at index. Its exclusive owner admits mutation of the reciprocal neighbors.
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
        let (mut last, mut hook) = (first, self);
        for &index in rest {
            let next = unsafe { store.hook(index) };
            hook.next.set(index.raw());
            next.previous.set(last.raw());
            (last, hook) = (index, next);
        }
        let lane = (u32::MAX - endpoint.get()) as usize;
        let head = unsafe { store.heads().as_ref().get_unchecked(lane) };
        let adjacent = tagged::raw::Head::adjacent::<FRONT>(head)
            .map(|index| (index, unsafe { store.hook(index) }.parts()));
        unsafe {
            depot::raw::EndpointHook::splice::<FRONT, _>(
                head,
                (first, &self.previous),
                (last, &hook.next),
                endpoint.get(),
                adjacent,
            );
        }
        last
    }

    /// # Safety
    /// This hook is linked at index in this exclusively held root.
    /// Its reciprocal neighbors and endpoint domain remain unchanged.
    pub unsafe fn unlink<S: depot::raw::TagStore>(&self, store: &S, index: links::Index) {
        unsafe {
            self.bypass(store);
            self.parts().clear(index);
        }
    }

    /// # Safety
    /// This hook is linked in the exclusive store. Its owner must replace
    /// its link words before exposing the detached slot.
    pub(in crate::depot) unsafe fn bypass<S: depot::raw::TagStore>(&self, store: &S) {
        let previous = unsafe { Self::resolve(self.previous.get(), store) };
        let next = unsafe { Self::resolve(self.next.get(), store) };
        unsafe { depot::raw::EndpointHook::detach(previous, next) };
    }

    /// # Safety
    /// This initialized hook is the endpoint's front in this exclusive root.
    pub unsafe fn unlink_front<S: depot::raw::TagStore>(
        &self,
        store: &S,
        endpoint: NonZero<u32>,
        index: links::Index,
    ) {
        let lane = (u32::MAX - endpoint.get()) as usize;
        let head = unsafe { store.heads().as_ref().get_unchecked(lane) };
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
        let endpoint = endpoint.get();
        let previous = depot::raw::Neighbor::head(endpoint, head);
        let next = self.next.get();
        let next = if next == endpoint {
            depot::raw::Neighbor::head(endpoint, head)
        } else {
            let index = unsafe { links::Index::new_raw(next) };
            depot::raw::Neighbor::node(next, unsafe { store.hook(index) }.parts())
        };
        unsafe {
            depot::raw::EndpointHook::detach(previous, next);
            self.parts().clear(index);
        }
    }

    /// # Safety
    /// The word belongs to this root's unchanged initialized reciprocal topology.
    unsafe fn resolve<S: depot::raw::TagStore>(
        word: u32,
        store: &S,
    ) -> depot::raw::Neighbor<'_, S::Head> {
        if store.is_node(word) {
            let index = unsafe { links::Index::new_raw(word) };
            depot::raw::Neighbor::node(word, unsafe { store.hook(index) }.parts())
        } else {
            let lane = (u32::MAX - word) as usize;
            depot::raw::Neighbor::head(word, unsafe { store.heads().as_ref().get_unchecked(lane) })
        }
    }
}

// SAFETY: tagged hooks distinguish detached indices from admitted lane endpoints.
unsafe impl depot::raw::IndexedHook for Hook {
    type Head = links::raw::Chain;
    type Chain = ();

    fn new(index: links::Index, next: Option<links::Index>) -> Self {
        Self {
            previous: cell::Cell::new(index.raw()),
            next: cell::Cell::new(links::Index::encode(next)),
        }
    }

    fn is_linked(&self, index: links::Index) -> bool {
        Hook::is_linked(self, index)
    }

    fn next(&self) -> u32 {
        self.next.get()
    }
}

const _: () = assert!(mem::size_of::<Hook>() == 2 * mem::size_of::<u32>());
