use std::marker;

use crate::depot::{
    arena::slab::{self, key::Handle},
    map::keyed::exact,
};

/// A raw identity proven emitted by a live key in this exact key domain.
#[repr(transparent)]
pub struct Stored<K: crate::depot::raw::Key> {
    raw: K::Raw,
    marker: KeyDomain<K>,
}

type KeyDomain<K> = marker::PhantomData<(K, fn(K) -> K)>;

impl<Tag, const MAX: u32> Stored<Handle<Tag, MAX>> {
    pub(in crate::depot) const fn exact(word: exact::Stored<Handle<Tag, MAX>>) -> Self {
        Self {
            raw: word.get().get(),
            marker: marker::PhantomData,
        }
    }
}

impl<K: crate::depot::raw::Key> Stored<K> {
    pub fn into_raw(self) -> K::Raw {
        self.raw
    }
}

impl<I: Copy + Eq, D: Copy + Eq> From<exact::Stored<slab::raw::Packed<I, D>>>
    for Stored<slab::raw::Packed<I, D>>
{
    fn from(word: exact::Stored<slab::raw::Packed<I, D>>) -> Self {
        Self {
            raw: word.get().get(),
            marker: marker::PhantomData,
        }
    }
}
