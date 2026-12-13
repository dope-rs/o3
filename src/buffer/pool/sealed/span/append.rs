use crate::buffer::{
    self,
    pool::{self, owners, sealed},
    write::{consume::Error, edit},
};
use std::ops::Range;

/// A measured source admitted by the exclusively borrowed destination.
#[must_use = "commit publishes the admitted source"]
pub struct Append<'a, I, L = pool::Layout, M = pool::Owned>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    pub(in crate::buffer::pool) target: &'a mut pool::Span<owners::Plain<L>, M>,
    pub(in crate::buffer::pool) input: I,
}

impl<'a, I, L, M> Append<'a, I, L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    pub(in crate::buffer::pool) fn try_admit(
        room: usize,
        target: &'a mut pool::Span<owners::Plain<L>, M>,
        input: I,
    ) -> Result<Self, Error>
    where
        I: owners::Known,
    {
        Error::check(input.len(), room)?;
        Ok(Self { target, input })
    }

    /// Publishes the admitted input in its original destination.
    pub fn commit(self)
    where
        I: owners::Known,
    {
        let span = self.target;
        // SAFETY: Append owns the checked destination and the measured source together.
        unsafe { sealed::write_at(span, span.len(), &self.input) };
    }

    pub fn as_slice(&self) -> &[u8] {
        self.target.as_slice()
    }
}

impl<'a, 'source, L, M, const P: usize, const N: usize>
    Append<'a, owners::Measured<([u8; P], [&'source [u8]; N])>, L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    /// Admits an owned prefix and every source as one indivisible write.
    pub fn try_prefixed(
        target: &'a mut pool::Span<owners::Plain<L>, M>,
        prefix: [u8; P],
        sources: [&'source [u8]; N],
    ) -> Result<Self, Error> {
        let input = owners::Measured::try_prefixed((prefix, sources))?;
        Self::try_admit(buffer::raw::Exclusive::remaining(target), target, input)
    }
}

impl<'a, 's, L, M> Append<'a, owners::Measured<(&'s [u8], usize, &'s [u8])>, L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    pub fn try_repeated(
        target: &'a mut pool::Span<owners::Plain<L>, M>,
        record: &'s [u8],
        copies: usize,
        last: &'s [u8],
    ) -> Result<Self, Error> {
        let input = owners::Measured::repeated(record, copies, last);
        Self::try_admit(buffer::raw::Exclusive::remaining(target), target, input)
    }
}

#[repr(transparent)]
pub struct Field<const N: usize>(pool::Cursor);

impl<const N: usize> From<pool::Span> for Field<N> {
    fn from(lease: pool::Span) -> Self {
        const { assert!(N > 0 && N <= u32::MAX as usize) }
        Self(lease.into())
    }
}

impl<const N: usize> Field<N> {
    pub fn try_begin(&mut self, prefix: [u8; N]) -> Result<(), Error> {
        Append::try_prefixed(&mut self.0.lease, prefix, [])?.commit();
        self.0.head = self.0.lease.len;
        Ok(())
    }

    fn start(&self) -> Option<u32> {
        self.0.head.checked_sub(N as u32)
    }

    pub fn try_edit(&mut self) -> Result<edit::Edit<'_, N>, edit::Error> {
        let start = self.start().ok_or(edit::Error::new(0, N, 0))?;
        Ok(unsafe { buffer::raw::Exclusive::edit(&mut self.0.lease, start as usize) })
    }

    pub fn value(&self) -> (Range<usize>, &[u8]) {
        (self.0.head as usize..self.0.lease.len(), self.0.as_ref())
    }

    pub fn owner(&self) -> &pool::Span {
        &self.0.lease
    }

    pub fn cancel(&mut self) -> Option<&mut pool::Span> {
        let start = self.start()?;
        let lease = self.reset();
        lease.len = start;
        Some(lease)
    }

    pub fn reset(&mut self) -> &mut pool::Span {
        self.0.head = 0;
        &mut self.0.lease
    }

    pub fn into_span(self) -> pool::Span {
        self.0.lease
    }
}

const _: () = {
    assert!(size_of::<Field<7>>() == 3 * size_of::<usize>());
    assert!(size_of::<Append<'_, &[u8]>>() == 3 * size_of::<usize>());
    assert!(
        size_of::<Append<'_, &[u8], pool::Layout, pool::Borrowed<'_>>>() == 3 * size_of::<usize>()
    );
    assert!(
        size_of::<Append<'_, owners::Measured<([u8; 8], [&[u8]; 4])>>>() == 11 * size_of::<usize>()
    );
};
