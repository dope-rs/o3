use std::hash;

use crate::{
    base::num::bounded,
    buffer::{
        self,
        bytes::{bounded::Value, scope::Window},
        storage::{NonEmpty, inline},
        write::{self, Sink as _, consume::Error},
    },
};

pub(in crate::buffer) struct Split<'a>(&'a mut [u8], usize);

impl<'a> Split<'a> {
    pub(in crate::buffer) fn window<const N: usize, const S: usize, const MAX: u64>(
        window: Window<'a, N, S>,
        position: bounded::U64<0, MAX>,
    ) -> Self {
        const { assert!((MAX as u128) < N as u128, "bounds") };
        let (bytes, at) = window.into_parts();
        Self(bytes, at.get() + position.get() as usize + 1)
    }

    pub(in crate::buffer) fn parts(self) -> (&'a mut [u8], &'a mut [u8]) {
        // SAFETY: the window admits at + N, or the published length fits the array.
        unsafe { self.0.split_at_mut_unchecked(self.1) }
    }
}

/// Fixed-capacity owned bytes with an integer prefix length.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Bytes<const CAP: usize = { inline::CAPACITY }, L = u8> {
    pub(super) bytes: [u8; CAP],
    pub(in crate::buffer::storage) len: L,
}

impl<const CAP: usize, L: buffer::raw::Length> Bytes<CAP, L> {
    #[must_use]
    pub const fn new() -> Self {
        const {
            assert!(
                CAP <= L::MAX.get(),
                "inline byte capacity exceeds length field"
            )
        }
        Self {
            bytes: [0; CAP],
            len: L::ZERO,
        }
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, Error> {
        Ok(Self::from(Value::<&[u8], CAP>::try_from(bytes)?))
    }

    pub(in crate::buffer::storage) fn partition(&mut self) -> (&mut L, &mut [u8], &mut [u8]) {
        let len = self.len();
        let (used, spare) = Split(&mut self.bytes, len).parts();
        (&mut self.len, used, spare)
    }

    /// Reserves an exact region or returns its precise capacity shortfall.
    pub fn try_reserve(&mut self, amount: usize) -> Result<inline::Append<'_, L>, Error> {
        let mut grant = self.append();
        grant.output = Error::take_mut(&mut grant.output, amount)?;
        Ok(grant)
    }

    fn append(&mut self) -> inline::Append<'_, L> {
        let (len, _, output) = self.partition();
        inline::Append { output, len }
    }

    pub(in crate::buffer) fn spare(&mut self) -> Option<NonEmpty<inline::Append<'_, L>>> {
        let grant = self.append();
        grant.output.first()?;
        Some(NonEmpty(grant))
    }

    /// Reserves the largest prefix up to `amount` that currently fits.
    pub fn fit(&mut self, amount: usize) -> inline::Append<'_, L> {
        let mut grant = self.append();
        let _ = grant.fit(amount);
        grant
    }

    /// Replaces the suffix after `start`, admitting every source within `limit`.
    /// Both bounds are clamped to this owner's initialized length and capacity.
    /// Rejection leaves the complete backing and initialized length unchanged.
    pub fn try_replace<const N: usize>(
        &mut self,
        start: usize,
        limit: usize,
        slices: [&[u8]; N],
    ) -> Result<(), Error> {
        let start = start.min(self.len());
        let mut out = &mut self.bytes[..limit.min(CAP)];
        Error::take_mut(&mut out, start)?;
        let mut writer = write::raw::Slice::new(out);
        writer.write_slices(slices)?;
        self.len = L::from_usize(start + writer.len());
        Ok(())
    }

    pub fn truncate(&mut self, len: usize) {
        self.len.truncate(len);
    }

    pub fn clear(&mut self) {
        self.len = L::ZERO;
    }

    pub fn len(&self) -> usize {
        self.len.into_usize()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn available(&self) -> usize {
        CAP - self.len()
    }

    /// Returns the complete initialized backing without changing its prefix.
    pub fn backing_mut(&mut self) -> &mut [u8; CAP] {
        &mut self.bytes
    }
}

impl<const CAP: usize, L: buffer::raw::Length> Default for Bytes<CAP, L> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize, L: buffer::raw::Length, const N: usize> From<[u8; N]> for Bytes<CAP, L> {
    fn from(bytes: [u8; N]) -> Self {
        const { assert!(N <= CAP, "inline array must fit its backing capacity") };
        Self::from(Value::<&[u8], CAP>::prefix(&bytes))
    }
}

impl<const CAP: usize, L: buffer::raw::Length> From<Value<&[u8], CAP>> for Bytes<CAP, L> {
    fn from(source: Value<&[u8], CAP>) -> Self {
        let mut target = Self::new();
        inline::Fill::new(&mut target).finish(source);
        target
    }
}

impl<const CAP: usize, L: buffer::raw::Length> PartialEq for Bytes<CAP, L> {
    fn eq(&self, other: &Self) -> bool {
        self.as_ref() == other.as_ref()
    }
}

impl<const CAP: usize, L: buffer::raw::Length> Eq for Bytes<CAP, L> {}

impl<const CAP: usize, L: buffer::raw::Length> hash::Hash for Bytes<CAP, L> {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        self.as_ref().hash(state);
    }
}

impl<const CAP: usize, L: buffer::raw::Length> AsRef<[u8]> for Bytes<CAP, L> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: only the initialized prefix of this exact live owner is exposed.
        unsafe { self.bytes.get_unchecked(..self.len()) }
    }
}

impl<const CAP: usize, L: buffer::raw::Length> AsMut<[u8]> for Bytes<CAP, L> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.partition().1
    }
}
