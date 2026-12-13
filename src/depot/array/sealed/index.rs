use std::{mem, num};

use crate::{
    base::num::bounded,
    depot::{
        Bounds,
        array::{self, sealed},
    },
};

/// One position in a fixed array domain.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct Index<const N: usize, W = num::NonZero<u8>>(W);

impl<const N: usize> Index<N> {
    pub(in crate::depot) const VALID: () =
        assert!(N <= u8::MAX as usize, "compact array position must fit u8");

    const MASK: u8 = {
        let () = Self::VALID;
        assert!(N.is_power_of_two());
        (N - 1) as u8
    };

    /// Encodes an admitted offset below N.
    const fn from_offset(offset: u8) -> Self {
        let () = Self::VALID;
        Self(num::NonZero::<u8>::MIN.saturating_add(offset))
    }

    pub(in crate::depot) fn position(self) -> num::NonZero<u32> {
        self.0.into()
    }

    /// Admits one position and retains its fixed array bound.
    pub const fn new(index: usize) -> Option<Self> {
        if index >= N {
            return None;
        }
        Some(Self::from_offset(index as u8))
    }

    /// Selects the low bits of a power-of-two fixed domain.
    pub const fn mask(value: u8) -> Self {
        Self::from_offset(value & Self::MASK)
    }

    pub fn from_bit(index: impl array::raw::BitIndex<N>) -> Self {
        Self::from_offset(index.index() as u8)
    }

    /// Visits the fixed domain without discarding each position's bound.
    pub fn iter() -> impl DoubleEndedIterator<Item = Self> + ExactSizeIterator {
        let () = Self::VALID;
        (0..N as u8).map(Self::from_offset)
    }

    pub const fn at<const I: usize>() -> Self {
        Self::from_offset(array::Vacancy::<N>::at::<I>().index() as u8)
    }

    pub fn upper<K: Ord + ?Sized, T: AsRef<K>, const M: usize>(
        self,
        values: &[T; M],
        key: &K,
    ) -> Self {
        let keys = array::Len::<M>::gap(self).prefix(values);
        Self::from_offset(keys.partition_point(|value| value.as_ref() <= key) as u8)
    }

    /// Embeds this position in a larger fixed domain without another check.
    pub const fn widen<const M: usize>(self) -> Index<M> {
        let () = Index::<M>::VALID;
        const { assert!(N <= M) };
        Index(self.0)
    }

    /// Moves to the preceding position while retaining the narrower domain.
    pub fn previous<const M: usize>(self) -> Option<Index<M>> {
        array::Len::<M>::adjacent::<N>();
        num::NonZero::new(self.0.get() - 1).map(Index)
    }

    /// Advances one position into a wider domain that admits the successor.
    /// Stored values in `1..=N` become `2..=N + 1`, within the vacancy domain `1..=M`.
    pub fn next<const M: usize>(self) -> Index<M> {
        const { assert!(N < M) };
        Index::from_offset(self.0.get())
    }

    /// Inserts at this exact gap while initializing the complete larger array.
    pub fn insert<'a, T: Copy, const M: usize>(
        self,
        values: &[T; M],
        value: T,
        out: &'a mut mem::MaybeUninit<[T; N]>,
    ) -> &'a mut [T; N] {
        sealed::insert_at(&array::Vacancy::<N>(self.0.into()), values, value, out)
    }

    pub const fn index(self) -> usize {
        self.0.get() as usize - 1
    }

    /// Converts this position without checking its retained bound again.
    pub const fn into_u32<const MAX: u32>(self) -> bounded::raw::U32<0, MAX> {
        const { assert!(N.saturating_sub(1) <= MAX as usize) };
        // SAFETY: the position is below N, so its zero-based value is at most MAX.
        unsafe { bounded::raw::U32::from_proven(self.index() as u32) }
    }

    pub fn get<T>(self, values: &[T; N]) -> &T {
        array::Vacancy::<N>(self.0.into()).get(values)
    }

    pub fn get_mut<T>(self, values: &mut [T; N]) -> &mut T {
        array::Vacancy::<N>(self.0.into()).get_mut(values)
    }
}

impl<const N: usize> From<array::Vacancy<N>> for Index<N> {
    fn from(slot: array::Vacancy<N>) -> Self {
        array::raw::BitIndex::from_index(&slot)
    }
}

// SAFETY: the vacancy is below N and from_offset requires N <= 255,
// so the one-based byte preserves the exact position.
unsafe impl<const N: usize> array::raw::BitIndex<N> for Index<N> {
    fn index(self) -> usize {
        usize::from(self.0.get()) - 1
    }

    fn from_index(slot: &array::Vacancy<N>) -> Self {
        Self::from_offset(slot.index() as u8)
    }
}

fn ordinal<const N: usize>(index: usize) -> num::NonZero<u16> {
    const { assert!(N <= u16::MAX as usize) };
    num::NonZero::<u16>::MIN.saturating_add(index as u16)
}

impl<const N: usize> TryFrom<usize> for Index<N, num::NonZero<u16>> {
    type Error = Bounds;

    fn try_from(index: usize) -> Result<Self, Self::Error> {
        if index >= N {
            return Err(Bounds { index, capacity: N });
        }
        Ok(Self(ordinal::<N>(index)))
    }
}

impl<const N: usize> From<&array::Vacancy<N>> for Index<N, num::NonZero<u16>> {
    fn from(slot: &array::Vacancy<N>) -> Self {
        const { assert!(N > 0) };
        array::raw::BitIndex::from_index(slot)
    }
}

// SAFETY: the private positive word is the vacancy's ordinal plus one.
// The only constructor admits every position below N without truncation.
unsafe impl<const N: usize> array::raw::BitIndex<N> for Index<N, num::NonZero<u16>> {
    fn index(self) -> usize {
        usize::from(self.0.get()) - 1
    }

    fn from_index(slot: &array::Vacancy<N>) -> Self {
        Self(ordinal::<N>(slot.index()))
    }
}

impl<const N: usize> From<Index<N, num::NonZero<u16>>> for num::NonZero<u16> {
    fn from(index: Index<N, num::NonZero<u16>>) -> Self {
        index.0
    }
}

impl<const N: usize> From<Index<N, num::NonZero<u16>>> for array::Vacancy<N> {
    fn from(index: Index<N, num::NonZero<u16>>) -> Self {
        Self(index.0.into())
    }
}

const _: () = {
    assert!(mem::size_of::<Option<Index<256, num::NonZero<u16>>>>() == 2);
    assert!(mem::size_of::<Index<1>>() == 1);
    assert!(mem::size_of::<Option<Index<1>>>() == 1);
};
