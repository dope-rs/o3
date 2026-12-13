//! In-place initialization whose guard borrows the backing array.

use std::{marker, mem, slice};

use crate::{
    base::cell::region,
    depot::{
        array::{self, copy, sealed},
        capacity,
    },
};

pub(in crate::depot) struct Position<S, B> {
    brand: marker::PhantomData<*mut B>,
    pub(in crate::depot::array) at: usize,
    pub(in crate::depot::array) storage: S,
}

/// A borrowed prefix whose initialized positions retain one invariant identity.
pub struct Prefix<'a, 'id, T, const N: usize> {
    storage: array::Drain<'a, T>,
    brand: marker::PhantomData<*mut capacity::Domain<'id>>,
}

/// Exclusive admission to initialize one exact position in a scoped prefix.
#[must_use = "a prefix slot must be filled or abandoned"]
pub struct Slot<'a, 'b, 'id, T, const N: usize> {
    prefix: &'a mut Prefix<'b, 'id, T, N>,
    slot: array::Vacancy<N>,
}

pub struct Fill<'a, T, I, const N: usize> {
    pub(super) raw: &'a mut copy::Vec<T, N>,
    pub(super) source: I,
}

impl<T, I: Iterator, const N: usize> Fill<'_, T, I, N> {
    pub fn row(&mut self) -> Option<(I::Item, array::Vacant<'_, T, N>)> {
        let value = self.source.next()?;
        let slot = self.raw.len.slot();
        Some((
            value,
            array::Vacant {
                raw: self.raw,
                slot,
            },
        ))
    }
}

pub struct Rows<'a, 'source, T, V> {
    storage: array::Drain<'a, T>,
    source: slice::Iter<'source, V>,
}

pub struct Row<'loan, 'a, 'source, T, V> {
    source: &'source V,
    storage: &'loan mut array::Drain<'a, T>,
}

impl<'a, 'id, T, const N: usize> Prefix<'a, 'id, T, N> {
    pub fn new<U>(entries: &'a mut [mem::MaybeUninit<U>; N], _: region::Seed<'id>) -> Self {
        const {
            assert!(N <= u8::MAX as usize + 1);
            assert!(size_of::<T>() == size_of::<U>(), "size");
            assert!(align_of::<T>() == align_of::<U>(), "align");
        };
        Self {
            storage: array::Drain::empty(entries),
            brand: marker::PhantomData,
        }
    }

    pub fn vacancy(&mut self) -> Option<Slot<'_, 'a, 'id, T, N>> {
        let slot = self.extent().vacancy()?;
        Some(Slot { prefix: self, slot })
    }

    pub const fn extent(&self) -> array::Len<N> {
        array::Len(self.storage.extent() as u32)
    }

    pub fn as_slice(&self) -> &[T] {
        self.storage.as_slice()
    }

    pub fn as_mut_slice(&mut self) -> &mut [T] {
        self.storage.as_mut_slice()
    }

    pub fn get(&self, key: capacity::Key<'id, u8>) -> &T {
        sealed::key(Position {
            brand: self.brand,
            at: usize::from(*key.as_inner()),
            storage: self.as_slice(),
        })
    }

    pub fn get_mut(&mut self, key: capacity::Key<'id, u8>) -> &mut T {
        sealed::key_mut(Position {
            brand: self.brand,
            at: usize::from(*key.as_inner()),
            storage: self.as_mut_slice(),
        })
    }
}

impl<'id, T, const N: usize> Slot<'_, '_, 'id, T, N> {
    /// Initializes the admitted position before issuing its retained key.
    pub fn insert(self, value: T) -> capacity::Key<'id, u8> {
        capacity::Key::publish(
            Position {
                brand: self.prefix.brand,
                at: self.slot.index(),
                storage: &mut self.prefix.storage,
            },
            value,
        )
    }
}

impl<'a, 'source, T, V> Rows<'a, 'source, T, V> {
    pub fn new<U, const N: usize>(
        entries: &'a mut [mem::MaybeUninit<U>; N],
        source: &'source Prefix<'_, '_, V, N>,
    ) -> Self {
        Self {
            storage: array::Drain::empty(entries),
            source: source.as_slice().iter(),
        }
    }

    pub fn row(&mut self) -> Option<Row<'_, 'a, 'source, T, V>> {
        Some(Row {
            source: self.source.next()?,
            storage: &mut self.storage,
        })
    }

    pub fn as_slice(&self) -> &[T] {
        self.storage.as_slice()
    }
}

impl<'a, T, V> IntoIterator for Rows<'a, '_, T, V> {
    type Item = T;
    type IntoIter = array::Drain<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.storage
    }
}

impl<'source, T, V> Row<'_, '_, 'source, T, V> {
    pub fn source(&self) -> &'source V {
        self.source
    }

    pub fn insert(self, value: T) {
        array::Drain::publish(
            Position {
                brand: marker::PhantomData::<*mut ()>,
                at: self.storage.extent(),
                storage: self.storage,
            },
            value,
        );
    }
}

const _: () = assert!(size_of::<Prefix<'static, 'static, u8, 256>>() == 2 * size_of::<usize>());
