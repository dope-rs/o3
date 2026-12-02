use std::num::NonZero;

use crate::depot::{self, queue::links};

mod hook;
pub use hook::Hook;

/// # Safety
/// Default is empty; every projection retains this lane's original first/last cells.
/// TAIL equals tail presence; absent tails reject back adjacency; mutations preserve reciprocal links.
pub unsafe trait Head: Default {
    const TAIL: bool;

    fn first(&self) -> Option<links::Index>;
    fn adjacent<const FRONT: bool>(&self) -> Option<links::Index>;
    /// Returns this lane's original Chain when it owns a tail.
    fn tail(&self) -> Option<&links::raw::Chain>;

    /// # Safety
    /// This is the represented head in the exclusively held root. Removal
    /// retains payload destruction in that owner.
    unsafe fn pop_front<S: depot::raw::TagStore<Head = Self>>(
        &self,
        store: &S,
        endpoint: NonZero<u32>,
    ) -> Option<links::Index>
    where
        Self: Sized,
    {
        let index = self.first()?;
        let hook = unsafe { store.hook(index) };
        unsafe { hook.unlink_head(store, endpoint, self, index) };
        Some(index)
    }

    /// # Safety
    /// The caller preserves this lane's reciprocal first-node relation.
    unsafe fn set_first(&self, index: Option<links::Index>);
}

// SAFETY: Chain retains its original first and last cells and defaults to empty.
unsafe impl Head for links::raw::Chain {
    const TAIL: bool = true;

    fn first(&self) -> Option<links::Index> {
        self.first()
    }

    fn adjacent<const FRONT: bool>(&self) -> Option<links::Index> {
        if FRONT { self.first() } else { self.last() }
    }

    fn tail(&self) -> Option<&links::raw::Chain> {
        Some(self)
    }

    unsafe fn set_first(&self, index: Option<links::Index>) {
        self.set_first(index);
    }
}

// SAFETY: List owns only its first cell; it never admits back insertion.
unsafe impl Head for links::raw::List {
    const TAIL: bool = false;

    fn first(&self) -> Option<links::Index> {
        self.first()
    }

    fn adjacent<const FRONT: bool>(&self) -> Option<links::Index> {
        const { assert!(FRONT) };
        self.first()
    }

    fn tail(&self) -> Option<&links::raw::Chain> {
        None
    }

    unsafe fn set_first(&self, index: Option<links::Index>) {
        self.set(index);
    }
}
