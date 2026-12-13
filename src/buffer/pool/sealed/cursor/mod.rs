use std::{
    borrow::Borrow,
    mem::{self, MaybeUninit},
};

use crate::buffer::{
    self,
    pool::{self, owners, state},
    storage::sealed::{compact, range_mut},
    write::{
        self,
        consume::{self, Consume},
    },
};
use crate::mem::slot;

pub(in crate::buffer::pool) mod fill;
pub(in crate::buffer::pool) mod limit;

/// One consumable initialized range retaining its original pool root.
pub struct Cursor<L = pool::Layout, M = pool::Owned>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    pub(in crate::buffer::pool) lease: pool::Span<owners::Plain<L>, M>,
    pub(in crate::buffer::pool) head: u32,
}

impl<L, M> Cursor<L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    pub fn spare_len(&self) -> usize {
        self.lease.capacity().get() as usize - self.remaining()
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.lease.len = 0;
    }

    pub fn spare(&mut self) -> write::raw::Spare<'_> {
        if self.head != 0 {
            self.compact();
        }
        write::SpareExt::spare(&mut self.lease)
    }

    fn compact(&mut self) {
        let len = self.remaining();
        let data = buffer::raw::Exclusive::as_mut_ptr(&mut self.lease).cast();
        // SAFETY: this plain cursor exclusively owns the initialized span.
        unsafe { compact(data, mem::take(&mut self.head) as usize, len) };
        self.lease.len = len as u32;
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lease.len == self.head
    }

    pub fn try_append<'a, 'source>(
        &'a mut self,
        source: &'source [u8],
    ) -> Result<pool::Append<'a, &'source [u8], L, M>, consume::Error> {
        consume::Error::check(source.len(), self.spare_len())?;
        Ok(self.admit(source))
    }

    fn admit<I: owners::Known>(&mut self, input: I) -> pool::Append<'_, I, L, M> {
        if input.len() > self.lease.capacity().get() as usize - self.lease.len() {
            self.compact();
        }
        pool::Append {
            target: &mut self.lease,
            input,
        }
    }

    /// Copies the largest source prefix admitted by this cursor.
    pub fn write(&mut self, source: &[u8]) -> usize {
        let len = source.len().min(self.spare_len());
        self.admit(&source[..len]).commit();
        len
    }
}

const _: () = {
    assert!(size_of::<Cursor>() == 3 * size_of::<usize>());
    assert!(size_of::<Cursor<pool::Layout, pool::Borrowed<'static>>>() == 3 * size_of::<usize>());
};

impl<const CAPACITY: usize, M> Cursor<pool::Width<CAPACITY>, M> {
    pub fn try_advance(&mut self, amount: usize) -> Result<(), consume::Error> {
        consume::Error::check(amount, self.remaining())?;
        self.head += amount as u32;
        Ok(())
    }

    pub fn chunk<const MAX: usize>(
        live: slot::Occupied<'_, Self, (), slot::Tagged>,
    ) -> Result<buffer::raw::Chunk<'_, MAX>, slot::Occupied<'_, Self, (), slot::Tagged>> {
        const { assert!(CAPACITY <= MAX) }
        if live.get().is_empty() {
            return Err(live);
        }
        let cursor: &Self = live.into_mut();
        Ok(unsafe { buffer::raw::Chunk::new(cursor.as_ref()) })
    }

    /// Discards the previous prefix and lends the entire fixed-width slot.
    pub fn replace(&mut self) -> write::raw::Spare<'_, 0, MaybeUninit<u32>, impl Borrow<u32>> {
        self.head = 0;
        write::raw::Capacity::overwrite(&mut self.lease)
    }
}

unsafe impl<L, M> buffer::raw::Prefix for Cursor<L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn prefix(&self) -> (*mut MaybeUninit<u8>, u32) {
        buffer::raw::Prefix::prefix(&self.lease)
    }

    fn start(&self) -> u32 {
        self.head
    }
}

impl<L, M> AsRef<[u8]> for Cursor<L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn as_ref(&self) -> &[u8] {
        buffer::raw::Prefix::as_slice(self)
    }
}

impl<L, M> AsMut<[u8]> for Cursor<L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn as_mut(&mut self) -> &mut [u8] {
        let data = buffer::raw::Exclusive::as_mut_ptr(&mut self.lease).cast();
        // SAFETY: this same initialized suffix is exclusively borrowed.
        unsafe { range_mut(data, self.head as usize, self.remaining()) }
    }
}

impl<L> buffer::Residency for Cursor<L>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn resident(&self) -> usize {
        self.lease.capacity().get() as usize
    }
}

impl<L, M> Consume for Cursor<L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn remaining(&self) -> usize {
        (self.lease.len - self.head) as usize
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let len = self.remaining();
        if max < len {
            self.head += max as u32;
            max
        } else {
            self.clear();
            len
        }
    }
}

impl<L, M> write::Sink for Cursor<L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    type Error = consume::Error;

    fn write_slice(&mut self, source: &[u8]) -> Result<(), Self::Error> {
        self.try_append(source)?.commit();
        Ok(())
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        let input = owners::Measured::try_slices(slices, usize::MAX)?;
        consume::Error::check(input.len(), self.spare_len())?;
        self.admit(input).commit();
        Ok(())
    }
}

impl<L, M> From<pool::Span<owners::Plain<L>, M, state::Uninit>> for Cursor<L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn from(lease: pool::Span<owners::Plain<L>, M, state::Uninit>) -> Self {
        Self { lease, head: 0 }
    }
}
