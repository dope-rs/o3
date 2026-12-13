//! Fixed-capacity arrays whose initialized length is carried by [`Len`].

use std::{mem, ops, slice};

use crate::{
    depot::capacity,
    mem::{Lease, lease},
};

pub mod bits;
pub mod copy;
pub mod init;
pub mod raw;
mod sealed;
pub use sealed::{
    drain::Drain,
    index::Index,
    len::{Len, Vacancy},
    phase::{Detached, Fresh, Live, Outputs, Phase, Phases, Registered, Selection, Staged},
    radix::Radix,
    selected::{Field, Pending, Selected},
    sparse::Sparse,
    staging::{Merge, Staging},
};
pub mod sorted;

/// Exclusive proof for the exact next position in one inline vector.
#[must_use = "a vector vacancy must be filled or abandoned"]
pub struct Vacant<'a, T, const N: usize> {
    raw: &'a mut copy::Vec<T, N>,
    slot: Vacancy<N>,
}

impl<T, const N: usize> Vacant<'_, T, N> {
    /// Inspects the initialized prefix while this vacancy remains borrowed.
    pub fn as_slice(&self) -> &[T] {
        self.raw
    }

    /// Fills this exact vacancy and commits the vector's next length.
    pub fn insert(self, value: T) {
        self.slot.get_mut(&mut self.raw.entries).write(value);
        self.raw.len = self.slot.commit();
    }
}

/// An inline vector with a fixed capacity and an owned initialized prefix.
#[repr(transparent)]
pub struct Vec<T, const N: usize> {
    raw: copy::Vec<T, N>,
}

/// A consuming iterator that owns the unread suffix of an [`Vec`].
#[derive(Debug)]
#[repr(transparent)]
pub struct IntoIter<T, const N: usize> {
    raw: copy::IntoIter<T, N>,
}

/// Sole return entitlement for the iterator's most recently removed value.
/// Dropping this entitlement leaves the iterator advanced.
pub struct Withdrawn<'a, T, const N: usize> {
    source: &'a mut IntoIter<T, N>,
}

impl<T, const N: usize> Withdrawn<'_, T, N> {
    /// Returns the original position retained by this exclusive loan.
    pub fn index(&self) -> usize {
        self.source.raw.front.get().wrapping_sub(1)
    }
}

impl<T, const N: usize> crate::mem::Return for Withdrawn<'_, T, N> {
    type Item = T;

    fn return_item(self, item: T) {
        let cursor = &mut self.source.raw;
        let front = Len(cursor.front.0.wrapping_sub(1));
        front.slot().get_mut(&mut cursor.entries).write(item);
        cursor.front = front;
    }
}

impl<T, const N: usize> Vec<T, N> {
    pub const fn new() -> Self {
        Self {
            raw: sealed::from_prefix([]),
        }
    }

    pub fn from_one(value: T) -> Self {
        Self {
            raw: sealed::from_prefix([value]),
        }
    }

    pub fn fill(
        &mut self,
        len: Len<N>,
    ) -> init::Fill<'_, T, impl Iterator<Item = Vacancy<N>> + use<T, N>, N> {
        drop(self.drain());
        init::Fill {
            raw: &mut self.raw,
            source: len.positions(),
        }
    }

    /// Maps one bounded source into this destination while retaining its borrow.
    pub fn map_from<'a, U: Copy>(
        &mut self,
        source: &'a copy::Vec<U, N>,
    ) -> init::Fill<'_, T, slice::Iter<'a, U>, N> {
        drop(self.drain());
        init::Fill {
            raw: &mut self.raw,
            source: source.iter(),
        }
    }

    pub fn pop(&mut self) -> Option<T> {
        self.raw.pop()
    }

    pub fn push(&mut self, value: T) -> Result<(), T> {
        let Some(vacant) = self.vacancy() else {
            return Err(value);
        };
        vacant.insert(value);
        Ok(())
    }

    /// Borrows the exact next position when this vector has capacity.
    pub fn vacancy(&mut self) -> Option<Vacant<'_, T, N>> {
        self.raw.vacancy()
    }

    /// Returns the initialized-prefix length with its fixed capacity attached.
    pub const fn extent(&self) -> Len<N> {
        self.raw.extent()
    }

    /// Transfers the initialized prefix while retaining its original backing.
    pub fn drain(&mut self) -> Drain<'_, T> {
        Drain::take(&mut self.raw)
    }

    pub fn as_slice(&self) -> &[T] {
        &self.raw
    }
}

impl<T, const N: usize> Default for Vec<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> From<[T; N]> for Vec<T, N> {
    fn from(values: [T; N]) -> Self {
        Self {
            raw: sealed::from_prefix(values),
        }
    }
}

impl<T, const N: usize> ops::Deref for Vec<T, N> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        &self.raw
    }
}

impl<T, const N: usize> ops::DerefMut for Vec<T, N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.raw
    }
}

impl<T, const N: usize> IntoIterator for Vec<T, N> {
    type IntoIter = IntoIter<T, N>;
    type Item = T;

    fn into_iter(mut self) -> Self::IntoIter {
        let prefix = mem::replace(&mut self.raw, sealed::from_prefix([]));
        IntoIter {
            raw: copy::IntoIter::new(prefix),
        }
    }
}

impl<T, const N: usize> Drop for Vec<T, N> {
    fn drop(&mut self) {
        drop(self.drain());
    }
}

impl<T, const N: usize> IntoIter<T, N> {
    pub fn remaining(&self) -> capacity::Count {
        capacity::Count::new(self.raw.len() as u32)
    }

    /// Removes the next value under its exact return entitlement.
    /// Dropping the lease restores it; disarming the lease retains advancement.
    pub fn remove_front(&mut self) -> Option<Lease<Withdrawn<'_, T, N>, lease::Open>> {
        let value = self.raw.next()?;
        Some(Lease::open(Withdrawn { source: self }, value))
    }
}

impl<T, const N: usize> Iterator for IntoIter<T, N> {
    type Item = T;

    fn next(&mut self) -> Option<Self::Item> {
        self.raw.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.raw.size_hint()
    }
}

impl<T, const N: usize> ExactSizeIterator for IntoIter<T, N> {}

impl<T, const N: usize> Drop for IntoIter<T, N> {
    fn drop(&mut self) {
        sealed::release(&mut self.raw);
    }
}
