use std::{
    mem,
    num::NonZero,
    slice::{from_raw_parts_mut, from_ref},
};

pub use prefix::Prefix;
pub use reserved::Reserved;
pub use staged::Staged;
use staged::publish_suffix;

use crate::{
    alloc,
    alloc::VecExt as _,
    buffer::{self, bytes::bounded},
};

/// A destination whose individual writes append completely or not at all.
pub trait Sink {
    type Error;

    fn write_byte(&mut self, byte: u8) -> Result<(), Self::Error> {
        self.write_slice(from_ref(&byte))
    }

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;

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

pub trait Init: Sink {
    /// Initializes one complete source after capacity admission. A shortfall
    /// leaves the destination unchanged and does not call the initializer.
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error>;
}

/// Failure to copy an exact source into an empty destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError<E> {
    Prefix(NonZero<usize>),
    Write(E),
}

impl Sink for Vec<u8> {
    type Error = alloc::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        alloc::VecExt::try_reserve(self, bytes.len())?;
        // SAFETY: admission retained this complete disjoint source's suffix.
        unsafe {
            self.as_mut_ptr()
                .add(self.len())
                .copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
            publish_suffix(self, bytes.len());
        }
        Ok(())
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        use buffer::raw::Transfer as _;

        let len = slices
            .iter()
            .try_fold(0usize, |len, slice| len.checked_add(slice.len()))
            .ok_or(alloc::Error::Overflow)?;
        alloc::VecExt::try_reserve(self, len)?;
        let start = self.len();
        // SAFETY: successful admission retains room for every original disjoint source.
        unsafe { slices.copy_to(self.as_mut_ptr().add(start)) };
        // SAFETY: every admitted source initialized its exact reserved suffix.
        unsafe { publish_suffix(self, len) };
        Ok(())
    }
}

pub mod consume;
pub mod edit;
mod prefix;
pub mod raw;
mod reserved;
pub mod spans;
mod staged;

/// Appends to one vector without exposing or removing its existing prefix.
#[derive(Debug)]
pub struct Append<'a> {
    out: &'a mut Vec<u8>,
    start: usize,
}

impl<'a> Append<'a> {
    pub fn new(out: &'a mut Vec<u8>) -> Self {
        let start = out.len();
        Self { out, start }
    }

    pub fn append(&mut self) -> Append<'_> {
        Append::new(self.out)
    }

    /// Retains the owner and starts a new append at its current end.
    pub fn into_append(self) -> Self {
        Self::new(self.out)
    }

    pub fn try_fill(&mut self, len: usize, byte: u8) -> Result<(), alloc::Error> {
        crate::alloc::VecExt::try_reserve(self.out, len)?;
        // SAFETY: admission retains this exact exclusive suffix before writing it.
        unsafe {
            self.out
                .as_mut_ptr()
                .add(self.out.len())
                .write_bytes(byte, len)
        };
        // SAFETY: the complete admitted suffix is initialized above.
        unsafe { publish_suffix(self.out, len) };
        Ok(())
    }

    pub fn try_grow(&mut self, added: usize) -> Result<(), alloc::Error> {
        self.out.try_grow(added)
    }

    pub fn len(&self) -> usize {
        self.out.len() - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.out.len() == self.start
    }

    pub fn start(&self) -> usize {
        self.start
    }

    pub fn into_mut(self) -> &'a mut [u8] {
        // SAFETY: this exclusive append retains its original initialized prefix.
        unsafe { buffer::raw::range_mut(self.out.as_mut_ptr(), self.start, self.len()) }
    }

    pub fn rollback(self) {
        self.out.truncate(self.start);
    }
}

impl Sink for Append<'_> {
    type Error = alloc::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.out.write_slice(bytes)
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        self.out.write_slices(slices)
    }
}

impl Init for Append<'_> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        let added = source.len();
        alloc::VecExt::try_reserve(self.out, added)?;
        let start = self.out.len();
        // SAFETY: admission retains this initializer's exact exclusive suffix.
        unsafe {
            source.initialize(from_raw_parts_mut(
                self.out.as_mut_ptr().add(start).cast(),
                added,
            ))
        };
        // SAFETY: the initializer wrote the complete admitted suffix.
        unsafe { publish_suffix(self.out, added) };
        Ok(())
    }
}

impl AsRef<[u8]> for Append<'_> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: this exclusive owner only appends; rollback consumes it and
        // nested appends cannot remove this owner's prefix or remain borrowed.
        unsafe { buffer::raw::range(self.out.as_ptr(), self.start, self.len()) }
    }
}

impl AsMut<[u8]> for Append<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: only this append's initialized suffix is exposed, never its prefix.
        unsafe { buffer::raw::range_mut(self.out.as_mut_ptr(), self.start, self.len()) }
    }
}

const _: () = {
    assert!(mem::size_of::<Append<'static>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Append<'static>>>() == mem::size_of::<Append<'static>>());
    assert!(!mem::needs_drop::<Append<'static>>());
};

/// Publishes one initialized writer into its original target.
pub trait Commit: Sized {
    fn commit(out: raw::Spare<'_, 0, Self>);
}

impl Commit for u32 {
    fn commit(out: raw::Spare<'_, 0, Self>) {
        *out.target += out.len;
    }
}

impl Commit for bounded::Value<Vec<u8>> {
    fn commit(out: raw::Spare<'_, 0, Self>) {
        let target = &mut out.target.0;
        // SAFETY: the issuer admitted this same vector's final extent and capacity;
        // exclusive ownership retained its prefix while this suffix was initialized.
        unsafe { target.set_len(target.len() + out.len as usize) };
    }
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

impl<T: buffer::raw::Exclusive> SpareExt for T {
    fn spare(&mut self) -> raw::Spare<'_> {
        let (len, spare) = buffer::raw::Exclusive::spare_parts(self);
        // SAFETY: the owner retains both parts of its own exclusive suffix, and
        // its u32 capacity bounds their combined initialized length.
        unsafe { raw::Spare::from_parts(spare, len) }
    }

    fn try_prefix<const N: usize>(
        &mut self,
        offset: usize,
    ) -> Result<edit::Edit<'_, N>, edit::Error> {
        let capacity = buffer::raw::Exclusive::capacity(self);
        let pointer = buffer::raw::Exclusive::as_mut_ptr(self);
        let len = buffer::raw::Exclusive::len_mut(self);
        let used = *len as usize;
        if offset > used || N > used - offset {
            return Err(edit::Error::new(offset, N, used));
        }
        // SAFETY: admission selected an initialized array; this owner retains
        // it exclusively and the unpublished suffix is disjoint from it.
        let (prefix, spare) = unsafe {
            (
                &mut *pointer.add(offset).cast::<[u8; N]>(),
                from_raw_parts_mut(pointer.add(used), capacity as usize - used),
            )
        };
        // SAFETY: the same owner provides this spare suffix and length word.
        let spare = unsafe { raw::Spare::from_parts(spare, len) };
        Ok(edit::Edit::new(prefix, spare))
    }
}
