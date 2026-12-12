use pool::{borrowed, state};
use std::mem::MaybeUninit;

use crate::buffer::{self, pool, pool::owners};

/// An exclusive initialized range retaining its original pool and slot.
pub struct Slice<'pool, const SUFFIX: usize = 0> {
    pub(in crate::buffer::pool) span:
        pool::Span<owners::Plain, pool::Borrowed<'pool>, state::Initialized>,
    pub(in crate::buffer::pool) data: *mut u8,
}

impl<const SUFFIX: usize> buffer::Residency for Slice<'_, SUFFIX> {
    fn resident(&self) -> usize {
        self.span.capacity().get() as usize
    }
}

impl<'pool, const SUFFIX: usize> Slice<'pool, SUFFIX> {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.span.len as usize
    }

    pub fn as_slice(&self) -> &[u8] {
        buffer::raw::Prefix::as_slice(self)
    }

    pub fn split_mut(&mut self) -> (&mut [u8], &mut [u8; SUFFIX]) {
        pool::raw::split_mut(self)
    }

    pub fn into_whole(self) -> Slice<'pool> {
        Slice {
            span: self.span,
            data: self.data,
        }
    }
}

impl<'pool> Slice<'pool> {
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        self.split_mut().0
    }

    pub fn truncate(&mut self, len: usize) {
        self.span.truncate(len);
    }

    pub fn framing(&mut self) -> borrowed::Framing<'_, 'pool> {
        let base = owners::raw::Ptr::data(&self.span);
        borrowed::Framing {
            headroom: (self.data.addr() - base.addr().get()) as u32,
            payload: self,
        }
    }
}

// SAFETY: the slot remains occupied and immutable through this complete borrow.
unsafe impl<const SUFFIX: usize> buffer::raw::Prefix for Slice<'_, SUFFIX> {
    fn prefix(&self) -> (*mut MaybeUninit<u8>, u32) {
        (self.data.cast(), self.span.len)
    }
}

const _: () = {
    assert!(size_of::<Slice<'static>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Slice<'static>>>() == size_of::<Slice<'static>>());
};
