use std::{borrow::BorrowMut, num::NonZero, slice::from_ref};

pub use reserved::Reserved;
pub use sealed::{
    block::{Block, Grant, Pair, Parts},
    digits::Digits,
    output::{Output, Retained},
    vectors::{Append, Staged, Suffix},
};

use crate::{alloc, buffer};

pub struct Split<'writer, 'target, L = usize, N = usize> {
    head: raw::Stage<'writer, 'target, L, N>,
    capacity: usize,
    written: usize,
}

impl<L: BorrowMut<N>, N: buffer::raw::Length> Split<'_, '_, L, N> {
    pub fn head(&mut self) -> raw::Slice<'_, &mut usize> {
        self.head.body()
    }

    pub fn body(&mut self) -> raw::Slice<'_, &mut usize> {
        raw::body(self)
    }

    pub fn try_commit(self) -> Result<(), consume::Error> {
        raw::try_commit(self)
    }
}

pub struct Blocks<'i, 'o, const N: usize> {
    input: &'i [u8],
    out: Staged<'o, usize>,
}

impl<'i, 'o, const N: usize> Blocks<'i, 'o, N> {
    pub fn try_new(input: &'i [u8], out: &'o mut Vec<u8>) -> Result<Self, alloc::Error> {
        let out = Staged::try_reserve(out, input.len().saturating_mul(N))?;
        Ok(Self { input, out })
    }

    pub fn take(&mut self) -> Option<(u8, Block<'_, 'o, N>)> {
        let (&byte, rest) = self.input.split_first()?;
        self.input = rest;
        Some((byte, Block(&mut self.out)))
    }

    pub fn into_staged(self) -> Staged<'o, usize> {
        self.out
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Fill {
    Partial,
    Full,
}

pub(in crate::buffer) trait Destination {
    fn writer(&mut self) -> &mut impl raw::Writer;
}

impl<W: raw::Writer> Destination for W {
    fn writer(&mut self) -> &mut impl raw::Writer {
        self
    }
}

/// A destination whose individual writes append completely or not at all.
pub trait Sink {
    type Error;

    fn write_byte(&mut self, byte: u8) -> Result<(), Self::Error> {
        self.write_slice(from_ref(&byte))
    }

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;

    /// Appends two successive writes, retaining the first if the second fails.
    fn write_pair(&mut self, first: &[u8], second: &[u8]) -> Result<(), Self::Error> {
        self.write_slice(first)?;
        self.write_slice(second)
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error>;

    /// Copies exactly `source` into an empty owner, returning that owner on either outcome.
    /// Rejects its existing prefix before writing, or propagates the exact write failure.
    fn try_copy(mut self, source: &[u8]) -> Result<Self, (Self, CopyError<Self::Error>)>
    where
        Self: buffer::raw::Source + Sized,
    {
        if let Some(len) = NonZero::new(self.as_ref().len()) {
            return Err((self, CopyError::Prefix(len)));
        }
        if let Err(error) = self.write_slice(source) {
            return Err((self, CopyError::Write(error)));
        }
        Ok(self)
    }
}

pub trait Init<R = ()>: Sink {
    /// Initializes one complete source after capacity admission. A shortfall
    /// leaves the destination unchanged and does not call the initializer.
    fn try_init<I: buffer::raw::Initializer<R>>(&mut self, source: I) -> Result<(), Self::Error>;
}

/// Failure to copy an exact source into an empty destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError<E> {
    Prefix(NonZero<usize>),
    Write(E),
}

pub mod consume;
pub mod edit;
pub mod measured;
pub mod raw;
mod reserved;
mod sealed;

/// Publishes one initialized writer into its original target.
pub trait Commit: Sized {
    fn commit(out: raw::Spare<'_, 0, Self>);
}

/// Owners whose exclusive unpublished suffix starts one staged writer.
pub trait SpareExt: Sized {
    /// Starts a staged writer over this owner's unpublished suffix.
    fn spare(&mut self) -> raw::Spare<'_>;

    /// Stages the initialized prefix of `N` bytes at `offset` for editing.
    fn try_prefix<const N: usize>(
        &mut self,
        offset: usize,
    ) -> Result<edit::Edit<'_, N>, edit::Error>;
}
