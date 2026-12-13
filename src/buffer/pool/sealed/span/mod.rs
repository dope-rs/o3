use std::{mem, num};

use crate::{
    buffer,
    buffer::{
        pool,
        pool::{owners, sealed, state},
        resident::{AllocError, staging, write::Cause},
        storage::{self, sealed::compact},
        write::consume::Error,
    },
};

pub(in crate::buffer::pool) mod append;
pub(in crate::buffer::pool) mod text;

/// Owns one live slot edge and its initialized prefix. The backing and prefix
/// cannot be replaced independently through this capability.
#[derive(Debug)]
#[repr(C)]
pub struct Span<K: crate::buffer::raw::Backing = owners::Plain, M = pool::Owned, S = state::Uninit>
{
    pub(in crate::buffer::pool) slots: owners::raw::Ptr<K, S>,
    pub(in crate::buffer::pool) key: owners::Key,
    pub(in crate::buffer::pool) len: u32,
    pub(in crate::buffer::pool) root: M,
}

impl<'d> Span<owners::Resident<'d>> {
    pub(in crate::buffer) fn try_extend<I: owners::Known>(
        reserve: staging::Reserve<(&mut Self, &mut u32), &I>,
        slab: Option<&pool::Pool<state::Uninit, owners::Resident<'d>>>,
    ) -> Result<(), Cause> {
        let (span, target, input) = reserve.current();
        let cap = span.capacity();
        let end = span.len();
        let (span, start) = if let Err(tail) = Error::check(input.len(), cap.get() as usize - end) {
            if target > cap {
                let (need, room) = tail.into_parts();
                return Err(Cause::Capacity(Error::new(
                    need,
                    room + buffer::raw::Prefix::start(&reserve) as usize,
                )));
            }
            if !crate::mem::raw::Edge::is_unique(owners::raw::Ptr::entry(span).0) {
                let slab = slab.ok_or(Cause::Shared(tail))?;
                let next = slab.acquire().ok_or(Cause::Rotation(tail))?;
                let next = sealed::copy_in(next, &(buffer::raw::Prefix::as_slice(&reserve), input));
                let ((span, head), _, _) = reserve.into_parts();
                *head = 0;
                *span = next;
                return Ok(());
            }
            let ((span, head), _, _) = reserve.into_parts();
            let start = end - *head as usize;
            let data = owners::raw::Ptr::data(span).as_ptr();
            // SAFETY: the unique slot permits moving the live suffix over its prefix.
            unsafe { compact(data, mem::take(head) as usize, start) };
            (span, start)
        } else {
            let ((span, _), _, _) = reserve.into_parts();
            (span, end)
        };
        // SAFETY: admission covers the available suffix after any unique compaction.
        unsafe { sealed::write_at(span, start, input) };
        Ok(())
    }

    pub(in crate::buffer) fn try_staged<P, I: owners::Known>(
        reserve: staging::Reserve<&staging::Pool<'d, P>, (&[u8], I)>,
    ) -> Result<Self, AllocError> {
        let (pool, capacity, source) = reserve.into_parts();
        let layout = pool::NonEmpty::new(capacity);
        let seed = owners::raw::Block::<owners::Resident<'_>, state::Uninit>::try_seed(
            layout,
            pool.budget(),
        )?;
        let span = seed.into_span();
        Ok(sealed::copy_in(span, &source))
    }
}

const _: () = {
    assert!(size_of::<Span>() == 2 * size_of::<usize>());
    assert!(size_of::<Span<owners::Plain, pool::Borrowed<'static>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Span<owners::Resident<'static>>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<Span<owners::Plain, pool::Owned, state::Initialized>>() == 2 * size_of::<usize>()
    );
};

unsafe impl<K: buffer::raw::Backing, M, S> buffer::raw::Prefix for Span<K, M, S> {
    fn prefix(&self) -> (*mut mem::MaybeUninit<u8>, u32) {
        let pointer = owners::raw::Ptr::data(self).as_ptr().cast();
        (pointer, self.len)
    }
}

unsafe impl<L, M, S: state::State> buffer::raw::Exclusive for Span<owners::Plain<L>, M, S>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn as_mut_ptr(&mut self) -> *mut mem::MaybeUninit<u8> {
        owners::raw::Ptr::data(self).as_ptr().cast()
    }

    fn len_mut(&mut self) -> &mut u32 {
        &mut self.len
    }

    fn capacity(&self) -> u32 {
        self.capacity().get()
    }
}

impl<K: crate::buffer::raw::Backing, M, S> AsRef<[u8]> for Span<K, M, S> {
    fn as_ref(&self) -> &[u8] {
        buffer::raw::Prefix::as_slice(self)
    }
}

impl<S: state::State, L> pool::Span<owners::Plain<L>, pool::Owned, S>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    #[must_use]
    pub fn freeze(self) -> pool::Span<owners::Plain<L>, pool::Owned, pool::Frozen> {
        owners::raw::Ptr::freeze(self)
    }
}

impl<'pool, S: state::State, L> pool::Span<owners::Plain<L>, pool::Borrowed<'pool>, S>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    #[must_use]
    pub fn freeze(
        self,
    ) -> storage::Shared<Option<owners::Edge<owners::Plain<L>, pool::Borrowed<'pool>>>> {
        self.into_region().unwrap_or_default()
    }
}

impl<L, M> Span<owners::Plain<L>, M>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    pub fn try_append<'s>(
        &mut self,
        source: &'s [u8],
    ) -> Result<pool::Append<'_, &'s [u8], L, M>, Error> {
        let room = (self.capacity().get() - self.len) as usize;
        pool::Append::try_admit(room, self, source)
    }
}

impl pool::Span<owners::Plain<pool::Layout>, pool::Owned, state::Uninit> {
    /// Allocates one independently owned writable slot.
    pub fn try_new(cap: usize) -> Result<Self, pool::CreateError> {
        let layout = pool::NonEmpty::one(cap).map_err(pool::CreateError::Layout)?;
        let seed =
            owners::raw::Block::<owners::Plain<pool::Layout>, state::Uninit>::try_seed(layout)
                .map_err(pool::CreateError::Exhausted)?;
        Ok(seed.into_span())
    }
}

impl<K: crate::buffer::raw::Backing, M, S> Span<K, M, S> {
    pub(in crate::buffer) fn bind_region(
        owner: storage::NonEmpty<Self>,
    ) -> storage::Shared<Option<owners::Edge<K, M>>> {
        let span = owner.into_storage();
        let len = span.len();
        let data = owners::raw::Ptr::data(&span);
        let edge = Some(owners::Edge::from(span));
        // SAFETY: edge retains the exact live slot containing this initialized
        // range and is installed atomically with its extent.
        unsafe { storage::raw::Extent::new(data, len).bind(edge) }
    }

    fn into_region(self) -> Option<storage::Shared<Option<owners::Edge<K, M>>>> {
        storage::NonEmpty::span(self).map(Self::bind_region)
    }

    /// Index in the originating pool. The slot stays occupied while this span lives.
    pub const fn index(&self) -> usize {
        self.key.get() as usize
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub fn capacity(&self) -> num::NonZero<u32> {
        self.slots.shape().capacity()
    }

    pub fn as_slice(&self) -> &[u8] {
        buffer::raw::Prefix::as_slice(self)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl<K: buffer::raw::Backing, M, S> Drop for Span<K, M, S> {
    fn drop(&mut self) {
        // SAFETY: Span::drop transfers this exact live slot edge once.
        unsafe { owners::raw::Slot::release_span(self) };
    }
}

impl<K: crate::buffer::raw::Backing, M, S: state::State> Span<K, M, S> {
    pub fn truncate(&mut self, len: usize) {
        buffer::raw::Length::truncate(&mut self.len, len);
    }
}

impl<L, M, S: state::State> Span<owners::Plain<L>, M, S>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        buffer::raw::Exclusive::as_mut_slice(self)
    }
}

impl<L> Span<owners::Plain<L>, pool::Owned, pool::Frozen>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    #[must_use]
    pub fn into_shared(self) -> storage::Shared {
        self.into_region().map(Into::into).unwrap_or_default()
    }
}
