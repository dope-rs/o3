use std::{array::from_fn, mem, num, pin::Pin};

use crate::depot::{
    Bounds,
    array::{Index, sealed::Region},
    index::set,
};

/// A length proven to fit the fixed capacity `N`.
///
/// A zero-capacity array cannot manufacture a nonzero length.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Len<const N: usize>(pub(in crate::depot::array) u32);

/// Affine proof that one exact position remains after a fixed-array length.
#[must_use = "a fixed-array vacancy must be committed or abandoned"]
#[repr(transparent)]
#[derive(Debug)]
pub struct Vacancy<const N: usize>(pub(in crate::depot::array) num::NonZero<u32>);

impl<const N: usize> Len<N> {
    pub(in crate::depot::array) const VALID: () =
        assert!(N <= u32::MAX as usize, "inline array capacity must fit u32");

    pub(in crate::depot::array) const fn adjacent<const GAPS: usize>() {
        const { assert!(N < GAPS && N + 1 == GAPS) }
    }

    pub(in crate::depot::array) const fn gap<const GAPS: usize>(index: Index<GAPS>) -> Self {
        Self::adjacent::<GAPS>();
        Self(index.index() as u32)
    }

    pub const ZERO: Self = Self::exact::<0>();
    pub const ONE: Self = Self::exact::<1>();
    pub const MAX: Self = Self::exact::<N>();

    /// Constructs the length from a compile-time value within the capacity.
    pub const fn exact<const LENGTH: usize>() -> Self {
        let () = Self::VALID;
        const { assert!(LENGTH <= N, "capacity") };
        Self(LENGTH as u32)
    }

    pub const fn get(self) -> usize {
        self.0 as usize
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns the exact next position and the length after occupying it.
    pub const fn vacancy(self) -> Option<Vacancy<N>> {
        if self.0 >= N as u32 {
            return None;
        }
        Some(self.slot())
    }

    pub(in crate::depot::array) const fn slot(self) -> Vacancy<N> {
        Vacancy(num::NonZero::<u32>::MIN.saturating_add(self.0))
    }

    pub(in crate::depot::array) fn positions(self) -> impl Iterator<Item = Vacancy<N>> {
        (0..self.0).map(|index| Self(index).slot())
    }

    /// Borrows the prefix bounded by this retained length.
    pub fn prefix<T>(self, values: &[T; N]) -> &[T] {
        // SAFETY: the bounded length is at most the size of this array.
        Region(values.as_slice(), ..self.get()).read()
    }

    /// Borrows the mutable prefix bounded by this retained length.
    pub fn prefix_mut<T>(self, values: &mut [T; N]) -> &mut [T] {
        // SAFETY: the exclusive borrow retains the same bounded prefix.
        Region(values.as_mut_slice(), ..self.get()).write()
    }

    /// Yields disjoint pins into the bounded prefix.
    pub fn pins<'a, T>(
        self,
        items: Pin<&'a mut [T; N]>,
    ) -> impl ExactSizeIterator<Item = Pin<&'a mut T>> + 'a {
        // SAFETY: only the bounded prefix is reborrowed, without moving any element.
        let prefix = self.prefix_mut(unsafe { items.get_unchecked_mut() });
        // SAFETY: each disjoint element remains pinned by the array for its entire loan.
        prefix
            .iter_mut()
            .map(|item| unsafe { Pin::new_unchecked(item) })
    }
}

impl<const N: usize> TryFrom<usize> for Len<N> {
    type Error = Bounds;

    fn try_from(len: usize) -> Result<Self, Self::Error> {
        let () = Self::VALID;
        if len > N {
            return Err(Bounds {
                index: len,
                capacity: N,
            });
        }
        Ok(Self(len as u32))
    }
}

const fn offset(position: num::NonZero<u32>) -> usize {
    (position.get() - 1) as usize
}

impl<const N: usize> Vacancy<N> {
    /// Builds an array in order, passing each admitted position once.
    pub fn build<T>(mut make: impl FnMut(Self) -> T) -> [T; N] {
        let () = Len::<N>::VALID;
        from_fn(|index| make(Len::<N>(index as u32).slot()))
    }

    /// Admits one compile-time position within the fixed array domain.
    pub const fn at<const I: usize>() -> Self {
        let () = Len::<N>::VALID;
        const { assert!(I < N) };
        Len(I as u32).slot()
    }

    /// Returns the exact position owned by this vacancy.
    pub const fn index(&self) -> usize {
        offset(self.0)
    }

    pub fn from_entry<Tag, Raw, const P: usize>(
        entry: &set::Entry<&set::State<Tag, Raw, P, set::Fixed<N>>, Tag, Raw, P, set::Id<P>>,
    ) -> Self {
        Self(entry.position())
    }

    pub fn get<'a, T>(&self, values: &'a [T; N]) -> &'a T {
        // SAFETY: the vacancy's position is strictly below N.
        Region(values.as_slice(), offset(self.0)).read()
    }

    /// Borrows the same admitted position in a complete array.
    pub fn get_mut<'a, T>(&self, values: &'a mut [T; N]) -> &'a mut T {
        // SAFETY: the same affine position selects one element of the exclusive array.
        Region(values.as_mut_slice(), offset(self.0)).write()
    }

    /// Projects the pinned element at this admitted position.
    pub fn pin_mut<'a, T>(&self, items: Pin<&'a mut [T; N]>) -> Pin<&'a mut T> {
        // SAFETY: the selected element stays in the pinned array through destruction.
        unsafe { items.map_unchecked_mut(|values| self.get_mut(values)) }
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
