use std::{num::NonZero, ops, ptr};

pub(in crate::buffer) use empty::Empty;
pub(in crate::buffer) use init::{Complete, Init};
pub(in crate::buffer) use prefix::Prefix;
pub(in crate::buffer) use tag::Header;
pub use tag::Tag;

use crate::buffer::{
    self,
    storage::{self, alloc},
};

mod empty;
mod init;
mod prefix;
mod tag;

/// Completes consumption according to the actual backing's empty-owner policy.
pub trait End: Sized {
    const EMPTY: Option<Self>;
}

impl<O: Empty> End for O {
    const EMPTY: Option<Self> = Some(O::EMPTY);
}

/// # Safety
/// The sources retain immutable bytes whose sum equals the admitted capacity.
/// Copying initializes that complete disjoint destination exactly once.
pub(in crate::buffer) unsafe fn try_init<P: buffer::raw::Policy>(
    capacity: NonZero<u32>,
    sources: impl buffer::raw::Transfer,
    seed: P,
) -> Result<Init<P>, alloc::Error<P::Failure>> {
    let mut heap = buffer::raw::Heap::try_new(seed, capacity)?;
    // SAFETY: the retained sources exactly fill this fresh disjoint allocation.
    unsafe { sources.copy_to(heap.as_mut_ptr().cast()) };
    // SAFETY: copying every retained source initialized the complete allocation.
    Ok(unsafe { Init::new(heap) })
}

/// Opaque byte coordinates, usable only under an exact backing-owner proof.
/// Public raw contracts may borrow this representation; it exposes no safe views.
#[derive(Debug)]
#[repr(transparent)]
pub struct Extent(pub(super) ptr::NonNull<[u8]>);

impl Extent {
    pub(in crate::buffer) const EMPTY: Self = Self(ptr::NonNull::slice_from_raw_parts(
        ptr::NonNull::dangling(),
        0,
    ));

    /// # Safety
    /// The inclusive address range from `ptr` through `ptr + len` must not wrap.
    /// The allocation need not remain live; coordinates alone expose no bytes.
    pub(in crate::buffer) const unsafe fn new(ptr: ptr::NonNull<u8>, len: usize) -> Self {
        Self(ptr::NonNull::slice_from_raw_parts(ptr, len))
    }

    pub(in crate::buffer) fn from_bytes(bytes: &[u8]) -> Self {
        Self(ptr::NonNull::from(bytes))
    }

    pub(in crate::buffer) const fn len(&self) -> usize {
        self.0.len()
    }

    /// # Safety
    /// The owner retains this initialized immutable extent through every borrow and move.
    pub(in crate::buffer) const unsafe fn bind<O>(self, owner: O) -> storage::Shared<O> {
        storage::Shared { owner, bytes: self }
    }

    /// # Safety
    /// The range is ordered and contained in this exact nonwrapping extent.
    pub(in crate::buffer) unsafe fn restrict(&self, range: ops::Range<usize>) -> Self {
        let len = range.end - range.start;
        let pointer = self.0.cast::<u8>().as_ptr().wrapping_add(range.start);
        // SAFETY: the caller proves this subrange of the original nonwrapping extent.
        unsafe { Self::new(ptr::NonNull::new_unchecked(pointer), len) }
    }
}

const _: () = {
    assert!(size_of::<Extent>() == 2 * size_of::<usize>());
    assert!(usize::BITS >= 64);
};
