use std::{cell, mem::MaybeUninit, ops, ptr, slice};

use crate::{
    buffer::{
        self,
        storage::{self, inline},
        write,
    },
    mem,
};

mod from;
mod owners;

/// Opaque byte coordinates, usable only under an exact backing-owner proof.
/// Public raw contracts may borrow this representation; it exposes no safe views.
#[derive(Debug)]
#[repr(transparent)]
pub struct Extent(pub(in crate::buffer::storage) ptr::NonNull<[u8]>);

const _: () = {
    assert!(size_of::<Extent>() == 2 * size_of::<usize>());
    assert!(usize::BITS >= 64);
};

#[repr(C, align(8))]
#[derive(Debug)]
pub(in crate::buffer) struct Prefix<T: Copy = u32> {
    refs: mem::raw::Count,
    word: cell::Cell<T>,
}

// SAFETY: the inline backing is fully initialized; exclusive access preserves its prefix.
unsafe impl<const CAP: usize, L: buffer::raw::Length> buffer::raw::Target
    for inline::Bytes<CAP, L>
{
    fn capacity(&self) -> usize {
        CAP
    }

    fn truncate(&mut self, len: usize) {
        Self::truncate(self, len);
    }

    unsafe fn spare(&mut self) -> &mut [MaybeUninit<u8>] {
        write::raw::Writer::parts(self).1
    }

    unsafe fn complete(&mut self, amount: usize) {
        self.len = L::from_usize(self.len() + amount);
    }

    unsafe fn set_len(&mut self, len: usize) {
        self.len = L::from_usize(len);
    }
}

unsafe impl<const CAP: usize, L: buffer::raw::Length> write::raw::Writer for inline::Bytes<CAP, L> {
    type Len = L;

    fn parts(&mut self) -> (&mut L, &mut [MaybeUninit<u8>]) {
        let (len, _, spare) = self.partition();
        // SAFETY: the spare is exclusive and MaybeUninit has the byte layout.
        (len, unsafe {
            slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), spare.len())
        })
    }
}

impl Extent {
    pub(in crate::buffer) fn bytes<O>(owner: &storage::Shared<O>) -> &[u8] {
        // SAFETY: the owner's borrow retains these initialized immutable bytes.
        unsafe { owner.bytes.0.as_ref() }
    }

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

impl<T: Copy> Prefix<T> {
    pub(in crate::buffer) const fn empty(word: T) -> Self {
        Self {
            refs: mem::raw::Count::empty(),
            word: cell::Cell::new(word),
        }
    }

    pub(in crate::buffer) const fn one(word: T) -> Self {
        Self {
            refs: mem::raw::Count::one(),
            word: cell::Cell::new(word),
        }
    }

    pub(in crate::buffer) fn word(&self) -> T {
        self.word.get()
    }

    /// # Safety
    /// The caller must exclusively own this prefix's configuration state.
    pub(in crate::buffer) unsafe fn write(&self, word: T) {
        self.word.set(word);
    }
}

// SAFETY: each prefix keeps its nominal reference count at one immutable field address.
unsafe impl<T: Copy> mem::raw::Edge for Prefix<T> {
    fn count(&self) -> &mem::raw::Count {
        &self.refs
    }
}

// SAFETY: borrowing this proof retains exactly the source's original extent.
unsafe impl<T: buffer::raw::Source> buffer::raw::Source for storage::NonEmpty<T> {}

// SAFETY: the proof transfers the unchanged source with its original edge and extent.
unsafe impl<T> mem::raw::Convert<T> for storage::NonEmpty<T> {
    fn into(self) -> T {
        self.into_storage()
    }
}
