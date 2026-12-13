use std::mem::MaybeUninit;

use crate::{
    base::{Either, num::bounded},
    buffer::{self, bytes::bounded::Value, storage::sealed},
    mem::slot,
};

mod asmut;
mod asref;
mod field;

pub use field::Field;

/// An unchecked value awaiting its caller-owned extent proof.
#[repr(transparent)]
pub struct Input<T, const MAX: usize = { super::MAX }>(T);

impl<T, const MAX: usize> Input<T, MAX> {
    /// # Safety
    /// `value` must expose at most `MAX` bytes.
    /// Shared access must preserve the admitted extent.
    pub const unsafe fn new(value: T) -> Self {
        Self(value)
    }
}

impl<'a> Input<&'a [u8]> {
    /// # Safety
    /// The `len` bytes starting at `start` must lie within `storage` and stay initialized for `'a`.
    pub unsafe fn initialized(
        storage: &'a [MaybeUninit<u8>],
        start: usize,
        len: bounded::raw::U32<0, { super::MAX as u32 }>,
    ) -> Self {
        Self(unsafe { sealed::range(storage.as_ptr().cast(), start, len.into_usize()) })
    }
}

impl<'a, const MAX: usize> Input<&'a [u8], MAX> {
    /// Transfers the unchanged source and its admitted extent into a borrowed prefix.
    pub const fn into_prefix(self) -> Value<&'a [u8], MAX> {
        Value(self.0)
    }
}

impl<T> From<Input<T>> for Value<T> {
    /// Seals the original producer's extent proof into its bytes.
    fn from(proof: Input<T>) -> Self {
        Self(proof.0)
    }
}

pub trait Branch<T>: Sized {
    fn try_take<A>(
        slot: slot::Occupied<'_, (A, T), (), slot::Tagged>,
    ) -> Result<(A, Self), bounded::Overflow<{ super::MAX as u32 }>>
    where
        T: buffer::raw::Source;

    fn left<R>(self) -> Value<Either<T, R>>;
    fn right<L>(self) -> Value<Either<L, T>>;
}

impl<T> Branch<T> for Value<T> {
    fn try_take<A>(
        slot: slot::Occupied<'_, (A, T), (), slot::Tagged>,
    ) -> Result<(A, Self), bounded::Overflow<{ super::MAX as u32 }>>
    where
        T: buffer::raw::Source,
    {
        bounded::raw::U32::<0, { super::MAX as u32 }>::try_usize(slot.get().1.as_ref().len())?;
        let ((key, bytes), _) = slot.take();
        Ok((key, Self(bytes)))
    }

    fn left<R>(self) -> Value<Either<T, R>> {
        Value(Either::Left(self.0))
    }

    fn right<L>(self) -> Value<Either<L, T>> {
        Value(Either::Right(self.0))
    }
}

unsafe impl<L: buffer::raw::Source, R: buffer::raw::Source> buffer::raw::Source for Either<L, R> {}

unsafe impl<L: buffer::raw::Mutable, R: buffer::raw::Mutable> buffer::raw::Mutable
    for Either<L, R>
{
}
