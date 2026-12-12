use std::{cell, mem::MaybeUninit, num::NonZero, ops, ptr, slice, str};

use crate::{
    buffer::{
        self, bytes, resident,
        storage::{self, inline},
        write::{self, consume},
    },
    mem,
    mem::rc,
};

mod from;
mod init;
mod owners;
mod tag;

pub(in crate::buffer) use init::{Complete, Init};
pub use tag::Tag;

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
        let (len, _, spare) = inline_parts(self);
        // SAFETY: the spare is exclusive and MaybeUninit has the byte layout.
        (len, unsafe {
            slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), spare.len())
        })
    }
}

pub(super) fn inline_parts<const CAP: usize, L: buffer::raw::Length>(
    value: &mut inline::Bytes<CAP, L>,
) -> (&mut L, &mut [u8], &mut [u8]) {
    let len = value.len();
    // SAFETY: every operation on this owner publishes a length within its fixed backing.
    let (used, spare) = unsafe { value.bytes.split_at_mut_unchecked(len) };
    (&mut value.len, used, spare)
}

pub(super) fn inline_bytes<const CAP: usize, L: buffer::raw::Length>(
    value: &inline::Bytes<CAP, L>,
) -> &[u8] {
    // SAFETY: only the initialized prefix of this exact live owner is exposed.
    unsafe { value.bytes.get_unchecked(..value.len()) }
}

pub(super) fn fill_inline<
    'a,
    const LEFT: usize,
    const MAX: usize,
    const NEXT: usize,
    L: buffer::raw::Length,
>(
    fill: inline::Fill<'a, LEFT, L>,
    source: bytes::Prefix<'_, MAX>,
) -> (inline::Fill<'a, NEXT, L>, &'a mut [u8]) {
    const { assert!(MAX <= LEFT && NEXT == LEFT - MAX) }
    let bytes = source.as_slice();
    let pointer = fill.output.as_mut_ptr();
    // SAFETY: len <= MAX <= LEFT. The written prefix and NEXT-byte suffix are disjoint
    // regions of this consuming exclusive array loan, and neither outlives that loan.
    let (written, output) = unsafe {
        buffer::raw::Transfer::copy_to(bytes, pointer);
        (
            slice::from_raw_parts_mut(pointer, bytes.len()),
            &mut *pointer.add(bytes.len()).cast::<[u8; NEXT]>(),
        )
    };
    *fill.len = L::from_usize(fill.len.into_usize() + written.len());
    (
        inline::Fill {
            output,
            len: fill.len,
        },
        written,
    )
}

pub(super) fn replace_inline<const CAP: usize, L: buffer::raw::Length, const N: usize>(
    target: &mut inline::Bytes<CAP, L>,
    start: usize,
    limit: usize,
    slices: [&[u8]; N],
) -> Result<(), consume::Error> {
    let start = start.min(target.len());
    let end = consume::Error::checked_end(start, limit.min(CAP), &slices)?;
    // SAFETY: all source extents fit in order within the same exclusive backing.
    unsafe { buffer::raw::Transfer::copy_to(&slices, target.bytes.as_mut_ptr().add(start)) };
    target.len = L::from_usize(end);
    Ok(())
}

/// Opaque byte coordinates, usable only under an exact backing-owner proof.
/// Public raw contracts may borrow this representation; it exposes no safe views.
#[derive(Debug)]
#[repr(transparent)]
pub struct Extent(pub(super) ptr::NonNull<[u8]>);

impl Extent {
    pub(in crate::buffer) fn bytes<O>(owner: &storage::Shared<O>) -> &[u8] {
        // SAFETY: the owner's borrow retains these initialized immutable bytes.
        unsafe { owner.bytes.0.as_ref() }
    }

    pub(in crate::buffer) fn text<O: buffer::raw::Source>(text: &storage::Str<O>) -> &str {
        // SAFETY: Str admitted the unchanged source extent as UTF-8.
        unsafe { str::from_utf8_unchecked(text.as_bytes()) }
    }

    pub(in crate::buffer) fn retain<O: buffer::raw::Retain>(
        view: buffer::View<'_, storage::Shared<O>>,
    ) -> Result<storage::Shared<O>, rc::Error> {
        let owner = buffer::raw::Retain::try_retain(view.source.owner())?;
        // SAFETY: both the selected bytes and retaining edge come from this view.
        Ok(unsafe { Self::from_bytes(view.proof).bind(owner) })
    }

    /// Retains this validated range when its existing owner is independent.
    /// A scoped owner returns `None` without retaining or copying its bytes.
    pub(in crate::buffer) fn try_own(
        view: buffer::View<'_, storage::Shared<resident::State<'_>>>,
    ) -> Result<Option<storage::Shared>, rc::Error> {
        if view.is_empty() {
            return Ok(Some(storage::Shared::new()));
        }
        let owner = match &view.source.owner().0 {
            resident::Kind::Owned(owner) => Some(owner.try_clone()?),
            resident::Kind::Static => None,
            resident::Kind::Slice
            | resident::Kind::Resident(_)
            | resident::Kind::Accounted(_)
            | resident::Kind::Provided(_)
            | resident::Kind::Fixed(_) => return Ok(None),
        };
        // SAFETY: this view retains the exact source borrow and validated slice;
        // the selected independent edge keeps that same immutable extent live.
        Ok(Some(unsafe {
            Self::from_bytes(view.as_slice()).bind(owner)
        }))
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

pub(in crate::buffer) fn share<P: buffer::raw::Policy>(
    owner: storage::Owned<P>,
) -> Option<storage::Shared<crate::mem::raw::Owner<buffer::raw::Header<P>>>> {
    let heap = owner.allocation?;
    let len = NonZero::new(owner.len)?;
    // SAFETY: this heap retains the same owner's complete initialized prefix.
    Some(unsafe { buffer::raw::Header::into_range(heap.into_shared(), 0, len.get()) })
}

pub(in crate::buffer::storage) fn length<T: AsRef<[u8]>>(
    owner: &storage::NonEmpty<T>,
) -> NonZero<usize> {
    // SAFETY: only stable, nonempty sources can be admitted, and all exposed mutations preserve one byte.
    unsafe { NonZero::new_unchecked(owner.as_ref().len()) }
}

/// # Safety
/// The source retains a positive initialized prefix throughout this ownership.
pub(in crate::buffer) unsafe fn present<T: buffer::raw::Source>(owner: T) -> storage::NonEmpty<T> {
    storage::NonEmpty(owner)
}

// SAFETY: borrowing this proof retains exactly the source's original extent.
unsafe impl<T: buffer::raw::Source> buffer::raw::Source for storage::NonEmpty<T> {}

// SAFETY: the proof transfers the unchanged source with its original edge and extent.
unsafe impl<T> mem::raw::Convert<T> for storage::NonEmpty<T> {
    fn into(self) -> T {
        self.into_storage()
    }
}

/// # Safety
/// The amount is within this nonempty extent and leaves a nonempty suffix.
pub(in crate::buffer) unsafe fn consume<T: buffer::raw::Segment>(
    owner: &mut storage::NonEmpty<T>,
    amount: NonZero<usize>,
) {
    let extent = unsafe { owner.0.extent() };
    // SAFETY: the caller proved the strict prefix of this same extent.
    *extent = unsafe { extent.restrict(amount.get()..extent.len()) };
}

/// # Safety
/// The amount is a strict prefix; edge was retained from this exact backing.
pub(in crate::buffer) unsafe fn split<T: buffer::raw::Segment>(
    owner: &mut storage::NonEmpty<T>,
    amount: NonZero<usize>,
    edge: T::Backing,
) -> storage::NonEmpty<T> {
    let extent = unsafe { owner.0.extent() };
    // SAFETY: the two nonempty ranges partition the retained source.
    let prefix = unsafe { extent.restrict(0..amount.get()) };
    *extent = unsafe { extent.restrict(amount.get()..extent.len()) };
    storage::NonEmpty(unsafe { prefix.bind(edge) }.into())
}
