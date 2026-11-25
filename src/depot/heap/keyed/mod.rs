//! Generation-aware indexed minimum heaps.

pub use occupied::Occupied;

use crate::depot::index::Position;
mod occupied;
pub use vacant::Vacant;
mod vacant;

use std::mem;

use heap::{Live, keyed};

use crate::depot::{arena::slab::key, capacity, heap};

#[must_use = "an entry state must be committed to change the heap"]
pub enum Entry<'a, K: crate::depot::raw::Address, P: Ord, I: Position = u32> {
    Vacant(keyed::Vacant<'a, K, P, I>),
    Occupied(keyed::Occupied<'a, K, P, I>),
    Conflict(Conflict<K>),
}

/// A different generation currently owns the requested index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]

pub struct Conflict<K: crate::depot::raw::Address> {
    requested: K,

    current: K,
}

/// A key outside the heap's fixed domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Error<K: crate::depot::raw::Address> {
    pub(in crate::depot::heap) key: K,
    pub(in crate::depot::heap) capacity: usize,
}

impl<K: crate::depot::raw::Address> Conflict<K> {
    pub fn requested(&self) -> K {
        self.requested
    }
    pub fn current(&self) -> K {
        self.current
    }
}

impl<K: crate::depot::raw::Address> Error<K> {
    pub fn key(&self) -> K {
        self.key
    }
    pub const fn capacity(&self) -> usize {
        self.capacity
    }
}

const _: () = assert!(
    std::mem::size_of::<Min<key::Handle<(), 1>, usize>>() == 3 * std::mem::size_of::<usize>()
);
const _: () = assert!(
    std::mem::size_of::<Result<Entry<'static, key::Handle<(), 1>, usize>, Error<key::Handle<(), 1>>>>(
    ) == std::mem::size_of::<Entry<'static, key::Handle<(), 1>, usize>>()
);
const _: () = assert!(
    std::mem::size_of::<heap::Probe<keyed::Occupied<'static, key::Handle<(), 1>, usize>>>()
        == std::mem::size_of::<Entry<'static, key::Handle<(), 1>, usize>>()
);

/// A fixed-domain minimum heap addressed by complete generation keys.
pub type Min<K, P, I = u32, B = ()> = super::owner::Owner<K, P, (), I, (), B>;

impl<K: crate::depot::raw::Address, P: Ord, I: Position, B> Min<K, P, I, B> {
    fn allocate(count: capacity::Count) -> Result<Self, heap::Error> {
        Ok(Self::new(heap::Capacity::try_new(count)?.allocate()?))
    }

    pub fn first_entry(&mut self) -> Option<keyed::Occupied<'_, K, P, I, B>> {
        let entry = heap::Entry::first(self)?;
        let key = entry.value().identity;
        Some(keyed::Occupied {
            entry: entry.with_key(key),
        })
    }
}

impl<K: crate::depot::raw::Address, P: Ord, I: Position> Min<K, P, I> {
    pub fn entry(&mut self, key: K) -> Result<keyed::Entry<'_, K, P, I>, keyed::Error<K>> {
        let entry = heap::Lookup::try_new(self, key)?;
        Ok(match entry {
            heap::Lookup::Vacant(entry) => keyed::Entry::Vacant(keyed::Vacant { entry }),
            heap::Lookup::Occupied(entry) => keyed::Entry::Occupied(keyed::Occupied { entry }),
            heap::Lookup::Conflict(entry) => keyed::Entry::Conflict(keyed::Conflict {
                requested: entry.next,
                current: entry.value().identity,
            }),
        })
    }

    pub fn probe(&mut self, key: K) -> heap::Probe<keyed::Occupied<'_, K, P, I>> {
        heap::Lookup::probe(self, key, |entry| keyed::Occupied { entry })
    }

    pub fn try_new(capacity: capacity::Count) -> Result<Self, heap::Error> {
        Self::allocate(capacity)
    }

    pub fn retire(&mut self, key: K) {
        if let Some(slot) = heap::Slot::new(self, key) {
            slot.retire();
        }
    }

    pub fn peek(&self) -> Option<(K, &P)> {
        heap::raw::Store::peek(self)
    }
}

impl<K: crate::depot::raw::Address, P: Ord, C, I: Position> Live<(&'_ mut Min<K, P, I>, C), K> {
    /// Replaces the admitted physical position and returns its original authority.
    pub fn replace(self, priority: P) -> C {
        let (entry, source) = heap::Slot::from_source(self);
        entry.replace(priority);
        source
    }

    pub fn retire(self) -> C {
        let (entry, source) = heap::Slot::from_source(self);
        entry.retire();
        source
    }

    /// Clears the admitted physical position and returns its original authority.
    pub fn clear(self) -> C {
        let (entry, source) = heap::Slot::from_source(self);
        entry.clear();
        source
    }
}

const _: () = {
    let _: [(); mem::size_of::<keyed::Occupied<'static, key::Handle<(), 1>, usize>>()] =
        [(); 3 * mem::size_of::<usize>()];
    let _: [(); mem::size_of::<Option<keyed::Occupied<'static, key::Handle<(), 1>, usize>>>()] =
        [(); mem::size_of::<keyed::Occupied<'static, key::Handle<(), 1>, usize>>()];
};

type Admission<'a, K, P, I, C, F> = Live<(&'a mut keyed::Min<K, P, I>, C), K, F>;
