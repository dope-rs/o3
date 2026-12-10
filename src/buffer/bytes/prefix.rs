use std::array;

use crate::{
    base::num::bounded,
    buffer::{
        bytes::bounded::{MAX, Value},
        pool,
        storage::inline,
        write::consume,
    },
};

/// A borrowed byte prefix whose length is at most `MAX`.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
#[repr(transparent)]
pub struct Prefix<'a, const MAX: usize>(pub(in crate::buffer::bytes) &'a [u8]);

impl<'a, const MAX: usize> Prefix<'a, MAX> {
    /// Preserves the prefix's static length bound without checking its value.
    pub const fn len<const END: u32>(&self) -> bounded::raw::U32<0, END> {
        use crate::buffer::bytes::bounded;

        bounded::raw::count(*self)
    }

    pub fn try_new(bytes: &'a [u8]) -> Result<Self, consume::Error> {
        consume::Error::check(bytes.len(), MAX)?;
        Ok(Self(bytes))
    }

    #[must_use]
    pub fn from_cursor<const CAP: usize, M>(cursor: &'a pool::Cursor<pool::Width<CAP>, M>) -> Self {
        const { assert!(CAP <= MAX) }
        Self(cursor.as_ref())
    }

    #[must_use]
    pub fn new(bytes: &'a [u8]) -> Self {
        Self(&bytes[..bytes.len().min(MAX)])
    }

    #[must_use]
    pub const fn as_slice(&self) -> &'a [u8] {
        self.0
    }

    pub fn split_first(self) -> Option<(&'a u8, Self)> {
        let (head, tail) = self.0.split_first()?;
        Some((head, Self(tail)))
    }
}

impl<'a> From<Value<&'a [u8]>> for Prefix<'a, MAX> {
    fn from(bytes: Value<&'a [u8]>) -> Self {
        Self(bytes.into_inner())
    }
}

impl<'a, const MAX: usize> From<&'a [u8; MAX]> for Prefix<'a, MAX> {
    fn from(bytes: &'a [u8; MAX]) -> Self {
        Self(bytes)
    }
}

impl<'a, const MAX: usize> From<&'a array::IntoIter<u8, MAX>> for Prefix<'a, MAX> {
    fn from(bytes: &'a array::IntoIter<u8, MAX>) -> Self {
        Self(bytes.as_slice())
    }
}

impl<'a, const MAX: usize> From<&'a inline::Bytes<MAX>> for Prefix<'a, MAX> {
    fn from(bytes: &'a inline::Bytes<MAX>) -> Self {
        Self(bytes.as_ref())
    }
}

const _: () = {
    assert!(size_of::<Prefix<'static, 1>>() == size_of::<&'static [u8]>());
    assert!(align_of::<Prefix<'static, 1>>() == align_of::<&'static [u8]>());
};
