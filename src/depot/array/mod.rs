//! Fixed-capacity arrays whose initialized length is carried by [`Len`].

use std::{mem, num, ops};

use crate::{
    depot::capacity,
    mem::{Lease, lease},
};

pub mod bits;
pub mod copy;
mod index;
pub use index::Index;
pub mod init;
pub mod raw;
pub mod sorted;

/// A length proven to fit the fixed capacity `N`.
///
/// A zero-capacity array cannot manufacture a nonzero length.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Len<const N: usize>(pub(in crate::depot::array) u32);

/// An observed length beyond the fixed capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error {
    pub actual: usize,
    pub capacity: usize,
}

/// Affine proof that one exact position remains after a fixed-array length.
#[must_use = "a fixed-array vacancy must be committed or abandoned"]
#[repr(transparent)]
#[derive(Debug)]
pub struct Vacancy<const N: usize>(num::NonZero<u32>);

impl<const N: usize> Len<N> {
    pub(in crate::depot::array) const VALID: () =
        assert!(N <= u32::MAX as usize, "inline array capacity must fit u32");

    pub const ZERO: Self = {
        let () = Self::VALID;
        Self(0)
    };

    pub const ONE: Self = {
        let () = Self::VALID;
        assert!(N != 0, "zero-capacity array has no length one");
        Self(1)
    };

    /// Constructs the length from a compile-time value within the capacity.
    pub const fn exact<const LENGTH: usize>() -> Self {
        let () = Self::VALID;
        const { assert!(LENGTH <= N, "capacity") };
        Self(LENGTH as u32)
    }

    pub const MAX: Self = {
        let () = Self::VALID;
        Self(N as u32)
    };

    pub const fn get(self) -> usize {
        self.0 as usize
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn is_full(self) -> bool {
        self.0 == N as u32
    }

    /// Returns the exact next position and the length after occupying it.
    pub const fn vacancy(self) -> Option<Vacancy<N>> {
        if self.0 >= N as u32 {
            return None;
        }
        Some(Vacancy(num::NonZero::<u32>::MIN.saturating_add(self.0)))
    }

    fn positions(self) -> impl Iterator<Item = Vacancy<N>> {
        (0..self.0).map(|index| Vacancy(num::NonZero::<u32>::MIN.saturating_add(index)))
    }

    /// Borrows the prefix bounded by this retained length.
    pub fn prefix<T>(self, values: &[T; N]) -> &[T] {
        raw::prefix(self, values)
    }

    /// Borrows the mutable prefix bounded by this retained length.
    pub fn prefix_mut<T>(self, values: &mut [T; N]) -> &mut [T] {
        raw::prefix_mut(self, values)
    }
}

impl<const N: usize> TryFrom<usize> for Len<N> {
    type Error = Error;

    fn try_from(len: usize) -> Result<Self, Self::Error> {
        let () = Self::VALID;
        if len > N {
            return Err(Error {
                actual: len,
                capacity: N,
            });
        }
        Ok(Self(len as u32))
    }
}

impl<const N: usize> Vacancy<N> {
    /// Admits one compile-time position within the fixed array domain.
    pub const fn at<const I: usize>() -> Self {
        let () = Len::<N>::VALID;
        const { assert!(I < N) };
        Self(num::NonZero::<u32>::MIN.saturating_add(I as u32))
    }

    /// Returns the exact position owned by this vacancy.
    pub const fn index(&self) -> usize {
        (self.0.get() - 1) as usize
    }

    /// Borrows the same admitted position in a complete array.
    pub fn get_mut<'a, T>(&self, values: &'a mut [T; N]) -> &'a mut T {
        raw::at_mut(self, values)
    }

    /// Commits this vacancy and returns the resulting initialized length.
    pub const fn commit(self) -> Len<N> {
        Len(self.0.get())
    }
}

const _: () = {
    assert!(mem::size_of::<Vacancy<4>>() == mem::size_of::<u32>());
    assert!(mem::size_of::<Option<Vacancy<4>>>() == mem::size_of::<u32>());
};

impl<const N: usize> From<Len<N>> for usize {
    fn from(len: Len<N>) -> Self {
        len.get()
    }
}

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
        raw::restore(self, item);
    }
}

impl<T, const N: usize> Vec<T, N> {
    pub const fn new() -> Self {
        Self {
            raw: copy::Vec::EMPTY,
        }
    }

    pub fn from_one(value: T) -> Self {
        let mut owner = Self::new();
        owner.raw.init_array([value]);
        owner
    }

    pub fn from_fn(len: Len<N>, f: impl FnMut(Vacancy<N>) -> T) -> Self {
        Self {
            raw: copy::Vec::init(len, f),
        }
    }

    /// Maps one bounded source into this destination while retaining its borrow.
    pub fn map_from<'a, U: Copy>(
        &mut self,
        source: &'a copy::Vec<U, N>,
        make: impl FnMut(Vacancy<N>, &'a U) -> T,
    ) {
        self.raw.map_from(source, make);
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
    pub fn drain(&mut self) -> raw::Drain<'_, T> {
        raw::Drain::take(&mut self.raw)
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
        let mut owner = Self::new();
        owner.raw.init_array(values);
        owner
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
        let prefix = mem::replace(&mut self.raw, copy::Vec::EMPTY);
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
        raw::release(&mut self.raw);
    }
}
