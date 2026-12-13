use std::mem::MaybeUninit;

use crate::buffer::{
    self,
    pool::{self, borrowed, owners, state},
    storage::sealed::range_mut,
};

/// An exclusive initialized range retaining its original pool and slot.
pub struct Slice<'pool, const SUFFIX: usize = 0> {
    pub(in crate::buffer::pool::borrowed) span:
        pool::Span<owners::Plain, pool::Borrowed<'pool>, state::Initialized>,
    pub(in crate::buffer::pool::borrowed) data: *mut u8,
}

unsafe impl<const SUFFIX: usize> buffer::raw::Prefix for Slice<'_, SUFFIX> {
    fn prefix(&self) -> (*mut MaybeUninit<u8>, u32) {
        (self.data.cast(), self.span.len)
    }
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
        let prefix = self.len().wrapping_sub(SUFFIX);
        // SAFETY: Source admitted SUFFIX within this exclusive initialized range.
        unsafe {
            (
                range_mut(self.data, 0, prefix),
                &mut *self.data.add(prefix).cast::<[u8; SUFFIX]>(),
            )
        }
    }

    pub fn into_whole(self) -> Slice<'pool> {
        Slice {
            span: self.span,
            data: self.data,
        }
    }
}

impl<'pool> Slice<'pool> {
    #[must_use]
    pub fn freeze(self) -> Frozen<'pool> {
        Frozen(self)
    }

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

#[repr(transparent)]
pub struct Frozen<'pool>(Slice<'pool>);

impl AsRef<[u8]> for Frozen<'_> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl buffer::Residency for Frozen<'_> {
    fn resident(&self) -> usize {
        self.0.resident()
    }
}

unsafe impl buffer::raw::Source for Frozen<'_> {}

const _: () = {
    assert!(size_of::<Option<Frozen<'static>>>() == size_of::<Frozen<'static>>());
    assert!(size_of::<Slice<'static>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Slice<'static>>>() == size_of::<Slice<'static>>());
};
