use std::{convert::Infallible, num::NonZero};

use crate::buffer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Error<L: buffer::raw::Length = usize> {
    required: L::Positive,
    available: L,
}

impl<L: buffer::raw::Length + Ord> Error<L> {
    pub fn check(required: L, room: L) -> Result<(), Self> {
        if let Ok(need) = L::Positive::try_from(required)
            && required > room
        {
            return Err(Self {
                required: need,
                available: room,
            });
        }
        Ok(())
    }

    pub const fn into_parts(self) -> (L::Positive, L) {
        (self.required, self.available)
    }
}

impl Error {
    /// Classifies a nonempty request against a destination with no remaining capacity.
    pub const fn empty(required: NonZero<usize>) -> Self {
        Self::new(required, 0)
    }

    pub const fn new(required: NonZero<usize>, room: usize) -> Self {
        Self {
            required,
            available: room,
        }
    }

    pub fn take_mut<'a, T>(bytes: &mut &'a mut [T], required: usize) -> Result<&'a mut [T], Self> {
        let room = bytes.len();
        bytes
            .split_off_mut(..required)
            .ok_or_else(|| Self::short(required, room))
    }

    pub(in crate::buffer) fn take_chunk<T, const N: usize>(
        bytes: &mut [T],
    ) -> Result<(&mut [T; N], &mut [T]), Self> {
        let room = bytes.len();
        bytes
            .split_first_chunk_mut()
            .ok_or_else(|| Self::short(N, room))
    }

    pub(in crate::buffer::write) fn short(required: usize, room: usize) -> Self {
        Self::new(NonZero::<usize>::MIN.saturating_add(required - 1), room)
    }

    pub fn shortfall<const N: usize>(self, groups: [usize; N]) -> Self {
        Self::remaining(self.available, groups)
            .err()
            .unwrap_or(self)
    }

    pub(in crate::buffer) fn checked_end<const N: usize>(
        start: usize,
        capacity: usize,
        slices: &[&[u8]; N],
    ) -> Result<usize, Self> {
        Self::check(start, capacity)?;
        Ok(capacity - Self::remaining(capacity - start, slices.iter().map(|slice| slice.len()))?)
    }

    fn remaining(mut room: usize, groups: impl IntoIterator<Item = usize>) -> Result<usize, Self> {
        for len in groups {
            Self::check(len, room)?;
            room -= len;
        }
        Ok(room)
    }
}

impl From<Error<u32>> for Error {
    fn from(gap: Error<u32>) -> Self {
        Self::short(gap.required.get() as usize, gap.available as usize)
    }
}

impl From<Infallible> for Error {
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

const _: () = assert!(size_of::<Error>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Error<u32>>() == size_of::<u64>());
const _: () = assert!(size_of::<Option<Error<u32>>>() == size_of::<u64>());
const _: () = assert!(size_of::<Result<(), Error<u32>>>() == size_of::<u64>());
