use crate::buffer::{
    self,
    storage::{self, Shared},
};
use std::{
    num::NonZero,
    ptr,
    slice::{from_raw_parts, from_raw_parts_mut},
};

/// # Safety
/// The initialized range at `pointer.add(start)` stays retained for `'a`, without
/// overlapping exclusive access, and satisfies every `from_raw_parts` requirement.
pub(in crate::buffer) unsafe fn range<'a>(
    pointer: *const u8,
    start: usize,
    len: usize,
) -> &'a [u8] {
    // SAFETY: the caller proved this exact initialized subrange of one allocation.
    unsafe { from_raw_parts(pointer.add(start), len) }
}

/// # Safety
/// As [`range`], with exclusive access for `'a` and every `from_raw_parts_mut` requirement.
pub(in crate::buffer) unsafe fn range_mut<'a>(
    pointer: *mut u8,
    start: usize,
    len: usize,
) -> &'a mut [u8] {
    // SAFETY: the caller proved this exact initialized subrange and its exclusive retention.
    unsafe { from_raw_parts_mut(pointer.add(start), len) }
}

pub(in crate::buffer) unsafe fn compact(data: *mut u8, start: usize, len: usize) {
    unsafe { ptr::copy(data.add(start), data, len) };
}

pub(in crate::buffer) fn share<P: buffer::raw::Policy>(
    owner: storage::Owned<P>,
) -> Option<storage::Shared<crate::mem::raw::Owner<buffer::raw::Header<P>>>> {
    let heap = owner.allocation?;
    let len = NonZero::new(owner.len)?;
    // SAFETY: this heap retains the same owner's complete initialized prefix.
    Some(unsafe { buffer::raw::Header::into_range(heap.into_shared(), 0, len.get()) })
}

/// # Safety
/// The source retains a positive initialized prefix throughout this ownership.
pub(in crate::buffer) unsafe fn present<T: buffer::raw::Source>(owner: T) -> storage::NonEmpty<T> {
    storage::NonEmpty(owner)
}

/// # Safety
/// The amount is within this nonempty extent and leaves a nonempty suffix.
pub(in crate::buffer) unsafe fn consume<T: buffer::raw::Retained>(
    owner: &mut storage::NonEmpty<T>,
    amount: NonZero<usize>,
) {
    let shared: &mut Shared<T::Backing> = owner.0.borrow_mut();
    let extent = &mut shared.bytes;
    // SAFETY: the caller proved the strict prefix of this same extent.
    *extent = unsafe { extent.restrict(amount.get()..extent.len()) };
}

/// # Safety
/// The amount is a strict prefix; edge was retained from this exact backing.
pub(in crate::buffer) unsafe fn split<T: buffer::raw::Retained>(
    owner: &mut storage::NonEmpty<T>,
    amount: NonZero<usize>,
    edge: T::Backing,
) -> storage::NonEmpty<T> {
    let shared: &mut Shared<T::Backing> = owner.0.borrow_mut();
    let extent = &mut shared.bytes;
    // SAFETY: the two nonempty ranges partition the retained source.
    let prefix = unsafe { extent.restrict(0..amount.get()) };
    *extent = unsafe { extent.restrict(amount.get()..extent.len()) };
    storage::NonEmpty(unsafe { prefix.bind(edge) }.into())
}
