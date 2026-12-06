use crate::{buffer, buffer::pool::owners};
pub(in crate::buffer::pool) mod fill;
pub(in crate::buffer::pool) mod limit;

use pool::state;

use crate::buffer::{
    pool, storage, write,
    write::{SpareExt as _, consume},
};

/// One consumable initialized range retaining its original pool root.
pub struct Cursor<L = pool::Layout, M = pool::Owned>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub(in crate::buffer::pool) lease: pool::Span<owners::Plain<L>, M>,
    pub(in crate::buffer::pool) head: u32,
}

impl<L, M> Cursor<L, M>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub fn len(&self) -> usize {
        self.lease.len() - self.head as usize
    }

    pub fn spare_len(&self) -> usize {
        self.lease.capacity().get() as usize - self.len()
    }

    fn clear(&mut self) {
        self.head = 0;
        self.lease.truncate(0);
    }

    pub fn spare(&mut self) -> write::raw::Spare<'_> {
        pool::raw::compact(self);
        self.lease.spare()
    }

    pub(in crate::buffer::pool) fn compact_for(&mut self, len: usize) {
        if len > self.lease.capacity().get() as usize - self.lease.len() {
            pool::raw::compact(self);
        }
    }
}

const _: () = {
    assert!(size_of::<Cursor>() == 3 * size_of::<usize>());
    assert!(size_of::<Cursor<pool::Layout, pool::Borrowed<'static>>>() == 3 * size_of::<usize>());
};

impl<L, M> Cursor<L, M>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    fn advance(prefix: buffer::raw::Input<&mut Self, usize>) {
        let (target, amount) = prefix.into_parts();
        let head = target.head + amount as u32;
        if head as usize == target.lease.len() {
            target.clear();
        } else {
            target.head = head;
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn try_append<'a, 'source>(
        &'a mut self,
        source: &'source [u8],
    ) -> Result<pool::Append<'a, &'source [u8], L, M>, consume::Error> {
        let input = owners::Measured::slice(source);
        self.try_input(input)
    }

    fn try_input<I>(
        &mut self,
        input: owners::Measured<I>,
    ) -> Result<pool::Append<'_, I, L, M>, consume::Error> {
        consume::Error::check(input.len(), self.spare_len())?;
        self.compact_for(input.len());
        Ok(pool::Append {
            target: &mut self.lease,
            input,
        })
    }

    /// Copies the largest source prefix admitted by this cursor.
    pub fn write(&mut self, source: &[u8]) -> usize {
        let len = source.len().min(self.spare_len());
        let input = owners::Measured::slice(&source[..len]);
        self.compact_for(len);
        pool::Append {
            target: &mut self.lease,
            input,
        }
        .commit();
        len
    }
}

impl<L> Cursor<L>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    #[must_use]
    pub fn freeze(self) -> storage::Shared {
        pool::raw::into_shared(self.lease, self.head as usize).into()
    }
}

impl<'pool, L> Cursor<L, pool::Borrowed<'pool>>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    #[must_use]
    pub fn freeze(
        self,
    ) -> storage::Shared<Option<owners::Edge<owners::Plain<L>, pool::Borrowed<'pool>>>> {
        pool::raw::into_shared(self.lease, self.head as usize)
    }
}

impl<L, M> AsRef<[u8]> for Cursor<L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn as_ref(&self) -> &[u8] {
        pool::raw::view(self)
    }
}

impl<L, M> AsMut<[u8]> for Cursor<L, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn as_mut(&mut self) -> &mut [u8] {
        pool::raw::view_mut(self)
    }
}

impl<L, M> consume::Consume for Cursor<L, M>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    fn remaining(&self) -> usize {
        self.lease.len() - self.head as usize
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        buffer::raw::Input::try_new(self, amount).map(Self::advance)
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let selected = buffer::raw::Input::new(self, max);
        let amount = *selected.as_parts().1;
        Self::advance(selected);
        amount
    }
}

impl<L, M> write::Sink for Cursor<L, M>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    type Error = consume::Error;

    fn write_slice(&mut self, source: &[u8]) -> Result<(), Self::Error> {
        self.try_append(source)?.commit();
        Ok(())
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        let input = owners::Measured::try_slices(slices, usize::MAX)?;
        self.try_input(input)?.commit();
        Ok(())
    }
}

// SAFETY: this unique cursor cannot change its initialized extent through shared access.
unsafe impl<L, M> buffer::raw::Source for Cursor<L, M> where
    owners::Plain<L>: crate::buffer::raw::Backing
{
}

impl<L, M> From<pool::Span<owners::Plain<L>, M, state::Uninit>> for Cursor<L, M>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    fn from(lease: pool::Span<owners::Plain<L>, M, state::Uninit>) -> Self {
        Self { lease, head: 0 }
    }
}
