use std::marker;

use crate::depot::{
    array::{self, init},
    capacity::Domain,
};

/// An identity bounded by one invariant construction domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Key<'a, K> {
    key: K,
    brand: marker::PhantomData<fn(&'a ()) -> &'a ()>,
}

impl<'id> Key<'id, u8> {
    pub(in crate::depot) fn publish<T>(
        position: init::Position<&mut array::Drain<'_, T>, Domain<'id>>,
        value: T,
    ) -> Self {
        Self {
            key: array::Drain::publish(position, value) as u8,
            brand: marker::PhantomData,
        }
    }
}

impl<K> Key<'_, K> {
    pub const fn as_inner(&self) -> &K {
        &self.key
    }
}
