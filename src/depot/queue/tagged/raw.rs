use std::num::NonZero;

use crate::depot::{
    capacity,
    queue::{indexed::lanes::runtime, links},
    raw,
};

pub use super::hook::{pop_front, push, unlink, unlink_front};

/// Projects an already admitted lane of this exact immutable runtime extent.
pub fn endpoint<T, C: raw::Count, L: raw::Count, H: Head>(
    source: raw::Proof<(&runtime::Fifo<T, C, L, H>, usize), capacity::Physical>,
) -> NonZero<u32> {
    let (_, index) = source.into_inner();
    // SAFETY: Physical names a lane below this owner's u32 count, so MAX - index is nonzero.
    unsafe { NonZero::new_unchecked(u32::MAX - index as u32) }
}

/// Borrows the original head for an already admitted lane of this exact owner.
pub fn head<'a, T, C: raw::Count, L: raw::Count, H: Head>(
    source: raw::Proof<(&'a runtime::Fifo<T, C, L, H>, usize), capacity::Physical>,
) -> &'a H {
    let (store, index) = source.into_inner();
    // SAFETY: this same-owner Physical proof retains the head extent for the returned borrow.
    unsafe { raw::TagStore::heads(store).get_unchecked(index) }
}

/// # Safety
/// Default is empty; every projection retains this lane's original first/last cells.
/// TAIL equals tail presence; absent tails reject back adjacency; mutations preserve reciprocal links.
pub unsafe trait Head: Default {
    const TAIL: bool;

    fn first(&self) -> Option<links::Index>;
    fn adjacent<const FRONT: bool>(&self) -> Option<links::Index>;
    /// Returns this lane's original Chain when it owns a tail.
    fn tail(&self) -> Option<&links::Chain>;

    /// # Safety
    /// The caller preserves this lane's reciprocal first-node relation.
    unsafe fn set_first(&self, index: Option<links::Index>);
}

// SAFETY: Chain retains its original first and last cells and defaults to empty.
unsafe impl Head for links::Chain {
    const TAIL: bool = true;

    fn first(&self) -> Option<links::Index> {
        self.first()
    }

    fn adjacent<const FRONT: bool>(&self) -> Option<links::Index> {
        if FRONT { self.first() } else { self.last() }
    }

    fn tail(&self) -> Option<&links::Chain> {
        Some(self)
    }

    unsafe fn set_first(&self, index: Option<links::Index>) {
        self.set_first(index);
    }
}

// SAFETY: List owns only its first cell; it never admits back insertion.
unsafe impl Head for links::List {
    const TAIL: bool = false;

    fn first(&self) -> Option<links::Index> {
        self.first()
    }

    fn adjacent<const FRONT: bool>(&self) -> Option<links::Index> {
        const { assert!(FRONT) };
        self.first()
    }

    fn tail(&self) -> Option<&links::Chain> {
        None
    }

    unsafe fn set_first(&self, index: Option<links::Index>) {
        self.set(index);
    }
}
