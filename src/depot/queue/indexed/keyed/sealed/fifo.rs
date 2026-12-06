use std::{marker, mem};

use crate::depot::{
    self,
    arena::slab::key,
    index::Initialized,
    queue::{indexed::keyed, links},
};

/// An intrusive FIFO with two compact endpoints and an invariant key and link plane.
#[repr(transparent)]
pub struct Fifo<K: depot::raw::Address, P = ()> {
    pub(super) raw: links::raw::Chain,
    invariant: keyed::Domain<K, P>,
}

impl<K: depot::raw::Address, P> Default for Fifo<K, P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: depot::raw::Address, P> Fifo<K, P> {
    pub const fn new() -> Self {
        Self {
            raw: links::raw::Chain::new(),
            invariant: marker::PhantomData,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }

    /// Retains the first initialized endpoint with its original FIFO source.
    pub fn first<S: depot::raw::KeySource<P, Key = K>>(
        source: S,
    ) -> Option<depot::raw::Proof<(S, links::Index), Initialized<P>>> {
        let index = source.fifo().raw.first()?;
        // SAFETY: the source owns this endpoint and its initialized link plane.
        Some(unsafe { depot::raw::Proof::new((source, index)) })
    }

    /// Moves the complete source chain to the destination in constant time.
    pub fn append<S: depot::raw::KeyJoin<P, Key = K>>(owner: S) {
        let source = &owner.fifo().raw;
        let Some(head) = source.first() else { return };
        let target = &owner.target().raw;
        let join = if let Some(tail) = target.last() {
            // SAFETY: the exclusive owner retains both initialized endpoints in this plane.
            let first = S::link(unsafe { depot::raw::Proof::new((&owner, head)) });
            let last = S::link(unsafe { depot::raw::Proof::new((&owner, tail)) });
            Some((&first.raw, tail, &last.raw))
        } else {
            None
        };
        // SAFETY: both disjoint chains and their reciprocal endpoints remain borrowed.
        unsafe { target.splice(source, head, join) };
    }
}

const _: () = assert!(mem::size_of::<Fifo<key::Handle>>() == 2 * mem::size_of::<u32>());
