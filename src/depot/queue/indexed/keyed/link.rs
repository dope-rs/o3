use std::{marker, mem};

use crate::depot::{
    arena::slab::key,
    queue::{indexed::keyed, links},
};

/// One independently linkable hook tied to a complete generation-bearing key.
#[repr(transparent)]
pub struct Link<K: crate::depot::raw::Address, P = ()> {
    pub(super) raw: links::Hook,
    invariant: keyed::Domain<K, P>,
}

impl<K: crate::depot::raw::Address, P> From<links::Index> for Link<K, P> {
    fn from(index: links::Index) -> Self {
        Self {
            raw: links::Hook::new(index),
            invariant: marker::PhantomData,
        }
    }
}

const _: () = {
    assert!(mem::size_of::<Link<key::Handle>>() == 2 * mem::size_of::<u32>());
};
