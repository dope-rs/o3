use std::{cell, mem, num::NonZero};

use crate::{
    depot,
    depot::queue::{links, tagged},
    depot::raw::TagStore,
};

/// A compact link written only from a node index or a represented endpoint.
#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(transparent)]
pub(in crate::depot::queue::tagged) struct Link(u32);

impl Link {
    pub(in crate::depot::queue::tagged) const EMPTY: Self = Self(u32::MAX);

    pub(in crate::depot::queue::tagged) const fn node(index: links::Index) -> Self {
        Self(index.raw())
    }

    pub(in crate::depot::queue::tagged) const fn endpoint(endpoint: NonZero<u32>) -> Self {
        Self(endpoint.get())
    }

    fn resolve<S: crate::depot::raw::TagStore>(
        self,
        store: &S,
    ) -> depot::raw::Neighbor<'_, Self, S::Head> {
        if store.is_node(self.0) {
            // SAFETY: a node link is initialized in this immutable domain.
            let index = unsafe { links::Index::new_raw(self.0) };
            depot::raw::Neighbor::node(self, unsafe { store.hook(index) }.parts())
        } else {
            let lane = (u32::MAX - self.0) as usize;
            // SAFETY: linked hooks admit only endpoints minted by their owner's lane.
            depot::raw::Neighbor::head(self, unsafe { store.heads().as_ref().get_unchecked(lane) })
        }
    }
}

impl crate::depot::raw::EndpointWord for Link {
    const EMPTY: Self = Self::EMPTY;

    fn node(index: links::Index) -> Self {
        Self(index.raw())
    }

    fn raw(self) -> u32 {
        self.0
    }
}

/// A node's private compact membership; arbitrary words cannot be written.
#[repr(C)]
pub struct Hook {
    pub(in crate::depot::queue::tagged) previous: cell::Cell<Link>,
    pub(in crate::depot::queue::tagged) next: cell::Cell<Link>,
}

impl Hook {
    pub(in crate::depot::queue::tagged) fn parts(
        &self,
    ) -> crate::depot::raw::EndpointHook<'_, Link> {
        crate::depot::raw::EndpointHook {
            previous: &self.previous,
            next: &self.next,
        }
    }

    pub const fn new(index: links::Index) -> Self {
        Self {
            previous: cell::Cell::new(Link::node(index)),
            next: cell::Cell::new(Link::EMPTY),
        }
    }

    /// # Safety
    /// This hook is detached and belongs to the storage owner's free chain.
    pub(in crate::depot) unsafe fn next(&self) -> u32 {
        self.next.get().0
    }

    /// # Safety
    /// This hook is linked to this endpoint. Every other successor is an
    /// initialized node in the same frozen owner.
    pub unsafe fn next_in(&self, endpoint: NonZero<u32>) -> Option<links::Index> {
        let next = self.next.get();
        if next == Link::endpoint(endpoint) {
            None
        } else {
            // SAFETY: the non-endpoint link retains this lane's initialized successor.
            Some(unsafe { links::Index::new_raw(next.0) })
        }
    }

    pub fn is_linked(&self, index: links::Index) -> bool {
        self.previous.get() != Link::node(index)
    }

    /// Classifies the original detached node without issuing another owner.
    pub fn check<C>(&self, index: links::Index) -> Result<(), tagged::entry::Error<C>> {
        let previous = self.previous.get();
        if previous != Link::node(index) {
            return Err(tagged::entry::Error::Linked {
                index,
                previous: crate::depot::raw::EndpointWord::raw(previous),
                next: crate::depot::raw::EndpointWord::raw(self.next.get()),
            });
        }
        Ok(())
    }
}

// SAFETY: tagged hooks distinguish detached indices from admitted lane endpoints.
unsafe impl depot::raw::IndexedHook for Hook {
    type Head = links::Chain;
    type Chain = ();
    #[inline]
    fn new(index: links::Index, next: Option<links::Index>) -> Self {
        Self {
            previous: cell::Cell::new(Link::node(index)),
            next: cell::Cell::new(next.map_or(Link::EMPTY, Link::node)),
        }
    }
    fn is_linked(&self, index: links::Index) -> bool {
        self.is_linked(index)
    }
    unsafe fn next(&self) -> u32 {
        unsafe { Self::next(self) }
    }
}

/// # Safety
/// This exact root retains the represented endpoint and an initialized, detached hook
/// at index. Its exclusive owner admits mutation of the original reciprocal neighbors.
pub unsafe fn push<const FRONT: bool, S: TagStore>(
    store: &S,
    endpoint: NonZero<u32>,
    index: links::Index,
    hook: &Hook,
) {
    let lane = (u32::MAX - endpoint.get()) as usize;
    let head = unsafe { store.heads().as_ref().get_unchecked(lane) };
    let adjacent = tagged::raw::Head::adjacent::<FRONT>(head)
        .map(|index| (index, unsafe { store.hook(index) }.parts()));
    unsafe {
        hook.parts()
            .push::<FRONT, _>(head, index, Link::endpoint(endpoint), adjacent);
    }
}

/// # Safety
/// This initialized hook is linked at index in this exact exclusively held root.
/// Its stored reciprocal neighbors and endpoint domain remain unchanged.
pub unsafe fn unlink<S: TagStore>(store: &S, index: links::Index, hook: &Hook) {
    let previous = hook.previous.get().resolve(store);
    let next = hook.next.get().resolve(store);
    unsafe {
        depot::raw::EndpointHook::detach(previous, next);
        hook.parts().clear(index);
    };
}

/// # Safety
/// This initialized hook is the represented endpoint's front in this exclusive root.
pub unsafe fn unlink_front<S: TagStore>(
    store: &S,
    endpoint: NonZero<u32>,
    index: links::Index,
    hook: &Hook,
) {
    let lane = (u32::MAX - endpoint.get()) as usize;
    let head = unsafe { store.heads().as_ref().get_unchecked(lane) };
    // SAFETY: the retained input is this exact head's initialized front.
    unsafe { unlink_front_at(store, endpoint, head, index, hook) };
}

/// # Safety
/// This is the represented head in the exclusively held root. Raw removal retains
/// any payload obligation in that owner; all linked hooks are initialized.
pub unsafe fn pop_front<S: TagStore>(
    store: &S,
    endpoint: NonZero<u32>,
    head: &S::Head,
) -> Option<links::Index> {
    let index = tagged::raw::Head::first(head)?;
    // SAFETY: first names the initialized front in this same retained head and owner.
    let hook = unsafe { store.hook(index) };
    unsafe { unlink_front_at(store, endpoint, head, index, hook) };
    Some(index)
}

unsafe fn unlink_front_at<S: TagStore>(
    store: &S,
    endpoint: NonZero<u32>,
    head: &S::Head,
    index: links::Index,
    hook: &Hook,
) {
    let endpoint = Link::endpoint(endpoint);
    let previous = depot::raw::Neighbor::head(endpoint, head);
    let next = hook.next.get();
    let next = if next == endpoint {
        depot::raw::Neighbor::head(endpoint, head)
    } else {
        let index = unsafe { links::Index::new_raw(depot::raw::EndpointWord::raw(next)) };
        depot::raw::Neighbor::node(next, unsafe { store.hook(index) }.parts())
    };
    unsafe {
        depot::raw::EndpointHook::detach(previous, next);
        hook.parts().clear(index);
    };
}

const _: () = assert!(mem::size_of::<Hook>() == 2 * mem::size_of::<u32>());
