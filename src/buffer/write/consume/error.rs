use std::{convert::Infallible, num::NonZero};

use crate::buffer::write::spans;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    required: NonZero<usize>,
    available: usize,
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

    pub fn check(required: usize, room: usize) -> Result<(), Self> {
        if required <= room {
            return Ok(());
        }
        Err(Self::short(required, room))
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

    fn short(required: usize, room: usize) -> Self {
        Self::new(NonZero::<usize>::MIN.saturating_add(required - 1), room)
    }

    pub const fn into_parts(self) -> (NonZero<usize>, usize) {
        (self.required, self.available)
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

impl From<spans::Gap> for Error {
    fn from(gap: spans::Gap) -> Self {
        let (expected, actual) = gap.into_parts();
        Self::new(
            NonZero::<usize>::MIN.saturating_add(expected.get() as usize - 1),
            actual as usize,
        )
    }
}

impl From<Infallible> for Error {
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

const _: () = assert!(size_of::<Error>() == 2 * size_of::<usize>());
