use std::{
    borrow::BorrowMut,
    marker,
    mem::{self, MaybeUninit},
    ptr, slice,
};

use crate::buffer::{
    self,
    pool::{Span, owners::Plain},
    storage, write,
    write::{consume, edit},
};

mod commit;
mod cursor;
mod init;
mod sink;
mod spare;
mod spareext;

pub use cursor::Cursor;
pub(in crate::buffer) use spare::Capacity;
pub use spare::Spare;

/// # Safety
/// The complete sequence of writes fits within `limit()` for this unchanged source.
/// `write_bound` initializes the returned prefix of the exclusive target within that limit.
pub unsafe trait Bounded: Sized {
    fn limit(&self) -> usize;

    fn write<W: write::Sink>(&self, out: &mut W) -> Result<(), W::Error>;

    /// # Safety
    /// The exclusive target has space for this unchanged source's limit. Returns the initialized prefix length.
    unsafe fn write_bound(&self, target: &mut [MaybeUninit<u8>]) -> usize {
        let start = target.as_mut_ptr().cast();
        // SAFETY: the source contract bounds all writes within this admitted target.
        let mut cursor = unsafe { Cursor::new(target) };
        let Ok(()) = self.write(&mut cursor);
        // SAFETY: the bounded source advanced only within the admitted target.
        unsafe { cursor.0.offset_from_unsigned(start) }
    }
}

#[must_use = "commit the initialized header and body together"]
pub struct Header<'a, const N: usize> {
    head: &'a mut [MaybeUninit<u8>; N],
    body: &'a mut [MaybeUninit<u8>],
    target: &'a mut u32,
    len: u32,
}

impl<'a, const N: usize> Header<'a, N> {
    pub fn try_new(out: &'a mut Spare<'_>) -> Result<Self, consume::Error> {
        consume::Error::check(N, out.remaining())?;
        // SAFETY: the preceding admission covers the header in this same spare.
        Ok(unsafe { Self::new(out) })
    }

    /// # Safety
    /// The caller has admitted `N` bytes in this writer's remaining suffix.
    pub unsafe fn new(out: &'a mut Spare<'_>) -> Self {
        let (target, bytes) = buffer::raw::Exclusive::spare_parts(out);
        // SAFETY: admission supplies the fixed initialized-or-uninitialized header width.
        let (head, body) = unsafe { bytes.split_at_mut_unchecked(N) };
        // SAFETY: head has exactly N elements and retains their exclusive loan.
        let head = unsafe { &mut *head.as_mut_ptr().cast() };
        Self {
            head,
            body,
            target,
            len: 0,
        }
    }

    pub fn spare(&mut self) -> Spare<'_> {
        // SAFETY: the private count advances only over writes into this same body.
        unsafe {
            Spare::from_parts(
                self.body.get_unchecked_mut(self.len as usize..),
                &mut self.len,
            )
        }
    }

    pub fn commit(self, bytes: [u8; N]) {
        self.head.write_copy_of_slice(&bytes);
        *self.target += N as u32 + self.len;
    }
}

/// # Safety
/// The count and disjoint spare belong to one exclusive owner. Their sum fits Len.
pub(in crate::buffer) unsafe trait Writer {
    type Len: buffer::raw::Length;

    fn parts(&mut self) -> (&mut Self::Len, &mut [MaybeUninit<u8>]);
}

/// A checked writer exposing only its initialized prefix.
pub struct Slice<'a, L = usize, N = usize> {
    base: ptr::NonNull<u8>,
    len: L,
    capacity: usize,
    borrow: marker::PhantomData<(&'a mut [MaybeUninit<u8>], N)>,
}

impl<'a> Slice<'a> {
    pub fn new(out: &'a mut [u8]) -> Self {
        let capacity = out.len();
        Self::new_parts(ptr::NonNull::from(out).cast(), 0, capacity)
    }

    pub fn uninit(out: &'a mut [MaybeUninit<u8>]) -> Self {
        let capacity = out.len();
        Self::new_parts(ptr::NonNull::from(out).cast(), 0, capacity)
    }
}

impl<'a, N: buffer::raw::Length> Slice<'a, &'a mut N, N> {
    /// # Safety
    /// `len <= out.len() <= N::MAX`; the first `len` bytes are initialized.
    pub unsafe fn from_parts(out: &'a mut [MaybeUninit<u8>], len: &'a mut N) -> Self {
        let capacity = out.len();
        Self::new_parts(ptr::NonNull::from(out).cast(), len, capacity)
    }
}

impl<L, N> Slice<'_, L, N> {
    fn new_parts(base: ptr::NonNull<u8>, len: L, capacity: usize) -> Self {
        Self {
            base,
            len,
            capacity,
            borrow: marker::PhantomData,
        }
    }
}

impl<'a, L: BorrowMut<N>, N: buffer::raw::Length> Slice<'a, L, N> {
    pub fn len(&self) -> usize {
        N::into_usize(*self.len.borrow())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn remaining(&self) -> usize {
        self.capacity - self.len()
    }

    pub fn try_limit(mut self, required: usize, tail: usize) -> Result<Self, consume::Error> {
        let used = self.len();
        let room = (self.capacity - used).saturating_sub(tail);
        consume::Error::check(required, room)?;
        self.capacity = used + required;
        Ok(self)
    }

    /// # Safety
    /// Advance the count only over initialized bytes within the returned suffix.
    pub unsafe fn spare_parts(&mut self) -> (&mut N, &mut [MaybeUninit<u8>]) {
        let len = self.len.borrow_mut();
        let used = N::into_usize(*len);
        // SAFETY: this writer retains its entire exclusive range and its disjoint count.
        let out = unsafe {
            slice::from_raw_parts_mut(self.base.as_ptr().add(used).cast(), self.capacity - used)
        };
        (len, out)
    }

    /// Lends this writer's actual progress without lending its identity.
    pub fn reborrow(&mut self) -> Slice<'_, &mut N, N> {
        Slice::new_parts(self.base, self.len.borrow_mut(), self.capacity)
    }

    pub fn stage(&mut self) -> Stage<'_, 'a, L, N> {
        Stage {
            parent: self,
            len: 0,
        }
    }

    /// Returns exactly the written prefix under the original exclusive borrow.
    pub fn into_mut(self) -> &'a mut [u8] {
        // SAFETY: only successful writes extend this exact initialized prefix;
        // a lent count retains its parent's exclusive borrow for the returned slice.
        unsafe { buffer::raw::range_mut(self.base.as_ptr(), 0, self.len()) }
    }

    /// Succeeds only after the complete original output slice was written.
    pub fn try_complete(self) -> Result<(), consume::Error> {
        consume::Error::check(self.capacity, self.len())
    }

    pub fn try_fill(&mut self, source: impl buffer::raw::Initializer) -> Option<usize> {
        // SAFETY: only a successful full initialization advances this writer.
        let (count, suffix) = unsafe { self.spare_parts() };
        let added = source.len();
        if added != suffix.len() {
            return None;
        }
        // SAFETY: the stable initializer length equals the exclusive suffix.
        unsafe { source.initialize(suffix) };
        let end = N::into_usize(*count) + added;
        *count = N::from_usize(end);
        Some(end)
    }

    /// Stages adjacent head and body regions without advancing this writer.
    pub fn try_split(
        &mut self,
        head: usize,
        body: usize,
    ) -> Result<Split<'_, 'a, L, N>, consume::Error> {
        let room = self.remaining();
        consume::Error::check(head, room)?;
        consume::Error::check(body, room - head)?;
        Ok(Split {
            parent: self,
            head,
            capacity: head + body,
            head_len: 0,
            body_len: 0,
        })
    }
}

impl<L: BorrowMut<N>, N: buffer::raw::Length> AsRef<[u8]> for Slice<'_, L, N> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the original exclusive loan retains this initialized prefix.
        unsafe { buffer::raw::range(self.base.as_ptr(), 0, self.len()) }
    }
}

// SAFETY: the slice retains its own initialized count and bounded spare.
unsafe impl<L: BorrowMut<N>, N: buffer::raw::Length> Writer for Slice<'_, L, N> {
    type Len = N;

    fn parts(&mut self) -> (&mut N, &mut [MaybeUninit<u8>]) {
        // SAFETY: the caller receives this writer's original paired parts.
        unsafe { self.spare_parts() }
    }
}

/// An unpublished suffix retained by its original writer.
pub struct Stage<'writer, 'target, L = usize, N = usize> {
    parent: &'writer mut Slice<'target, L, N>,
    len: usize,
}

impl<L: BorrowMut<N>, N: buffer::raw::Length> Stage<'_, '_, L, N> {
    pub fn body(&mut self) -> Slice<'_, &mut usize> {
        // SAFETY: the exclusive parent loan retains its unchanged suffix.
        let base = unsafe { self.parent.base.add(self.parent.len()) };
        Slice::new_parts(base, &mut self.len, self.parent.remaining())
    }

    pub fn commit(self) {
        let len = self.parent.len.borrow_mut();
        *len = N::from_usize(N::into_usize(*len) + self.len);
    }
}

/// Unpublished adjacent regions retained by one parent writer.
pub struct Split<'writer, 'target, L = usize, N = usize> {
    parent: &'writer mut Slice<'target, L, N>,
    head: usize,
    capacity: usize,
    head_len: usize,
    body_len: usize,
}

impl<L: BorrowMut<N>, N: buffer::raw::Length> Split<'_, '_, L, N> {
    pub fn body(&mut self) -> Slice<'_, &mut usize> {
        // SAFETY: the admitted head separates this body's exact disjoint region.
        let base = unsafe { self.parent.base.add(self.parent.len() + self.head) };
        Slice::new_parts(base, &mut self.body_len, self.capacity - self.head)
    }

    /// Publishes the contiguous prefix only after the entire head is initialized.
    pub fn try_commit(self) -> Result<(), consume::Error> {
        consume::Error::check(self.head, self.head_len)?;
        let len = self.parent.len.borrow_mut();
        *len = N::from_usize(N::into_usize(*len) + self.head + self.body_len);
        Ok(())
    }
}

const _: () = {
    assert!(size_of::<Slice<'static>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Slice<'static>>>() == size_of::<Slice<'static>>());
    assert!(size_of::<Slice<'static, &'static mut usize>>() == 3 * size_of::<usize>());
    assert!(size_of::<Stage<'static, 'static>>() == 2 * size_of::<usize>());
    assert!(size_of::<Split<'static, 'static>>() == 5 * size_of::<usize>());
};

/// # Safety
/// The original count and exclusive suffix together fit L's domain.
pub(in crate::buffer) unsafe fn try_append<L: buffer::raw::Length, const N: usize>(
    (len, out): (&mut L, &mut [mem::MaybeUninit<u8>]),
    slices: [&[u8]; N],
) -> Result<(), consume::Error> {
    let added = consume::Error::checked_end(0, out.len(), &slices)?;
    // SAFETY: admission checked every stable fragment before the first copy.
    unsafe { copy((len, out), &slices, added) };
    Ok(())
}

/// # Safety
/// The source's complete byte count fits the original disjoint suffix and L.
unsafe fn copy<L: buffer::raw::Length, T: buffer::raw::Transfer + ?Sized>(
    (len, out): (&mut L, &mut [MaybeUninit<u8>]),
    source: &T,
    added: usize,
) {
    // SAFETY: the caller admitted the complete source in this original destination.
    unsafe { source.copy_to(out.as_mut_ptr().cast()) };
    *len = L::from_usize(len.into_usize() + added);
}

pub(in crate::buffer::write) fn edit<'a, const N: usize>(
    mut spare: Spare<'a>,
    prefix: &[u8; N],
) -> Result<edit::Edit<'a, N>, consume::Error> {
    let start = spare.len();
    write::Sink::write_slice(&mut spare, prefix)?;
    // SAFETY: this new array is initialized; the retained spare appends only after it.
    let prefix = unsafe { &mut *spare.pointer.as_ptr().add(start).cast::<[u8; N]>() };
    Ok(edit::Edit::new(prefix, spare))
}

// SAFETY: the editable header is disjoint from the nested writer's spare.
unsafe impl<const N: usize> Writer for edit::Edit<'_, N> {
    type Len = u32;

    fn parts(&mut self) -> (&mut u32, &mut [MaybeUninit<u8>]) {
        self.spare.parts()
    }
}

// SAFETY: the owned heap keeps its exclusive length and unpublished storage together.
unsafe impl<P: buffer::raw::Policy> Writer for storage::Owned<P> {
    type Len = u32;

    fn parts(&mut self) -> (&mut u32, &mut [MaybeUninit<u8>]) {
        buffer::raw::Exclusive::spare_parts(self)
    }
}

// SAFETY: the writable plain slot uniquely retains its length and spare bytes.
unsafe impl<L, M> Writer for Span<Plain<L>, M>
where
    Plain<L>: buffer::raw::Backing,
{
    type Len = u32;

    fn parts(&mut self) -> (&mut u32, &mut [MaybeUninit<u8>]) {
        buffer::raw::Exclusive::spare_parts(self)
    }
}

/// # Safety
/// Exclusively retain `len` initialized bytes beyond the unchanged vector length, within capacity.
unsafe fn publish_suffix(out: &mut Vec<u8>, len: usize) -> &mut [u8] {
    let start = out.len();
    // SAFETY: the caller retained this initialized suffix within capacity.
    unsafe { out.set_len(start + len) };
    // SAFETY: publication cannot reallocate; this initialized suffix retains out's
    // exclusive borrow. An empty suffix uses the valid end or dangling empty pointer.
    unsafe { buffer::raw::range_mut(out.as_mut_ptr(), start, len) }
}

pub(in crate::buffer::write) fn fill(
    out: &mut Vec<u8>,
    len: usize,
    byte: u8,
) -> Result<(), crate::alloc::Error> {
    crate::alloc::VecExt::try_reserve(out, len)?;
    // SAFETY: the entire exclusively reserved region is initialized before publication.
    unsafe {
        out.spare_capacity_mut().as_mut_ptr().write_bytes(byte, len);
        publish_suffix(out, len);
    }
    Ok(())
}

pub(in crate::buffer::write) fn suffix<'a>(append: &'a write::Append<'_>) -> &'a [u8] {
    // SAFETY: nested writes cannot remove the append's initialized prefix.
    unsafe { append.out.get_unchecked(append.start..) }
}

pub(in crate::buffer::write) fn suffix_mut(append: write::Append<'_>) -> &mut [u8] {
    // SAFETY: exclusive ownership retains the saved initialized prefix for this loan.
    unsafe { append.out.get_unchecked_mut(append.start..) }
}

pub(in crate::buffer::write) fn commit<L: buffer::raw::Length>(
    stage: write::Staged<'_, L>,
) -> &mut [u8] {
    // SAFETY: the consumed reservation retains the complete initialized stage.
    unsafe { publish_suffix(stage.out, stage.len.into_usize()) }
}

// SAFETY: the vector is exclusively reserved, with unpublished writes counted in L.
unsafe impl<L: buffer::raw::Length> Writer for write::Staged<'_, L> {
    type Len = L;

    fn parts(&mut self) -> (&mut L, &mut [MaybeUninit<u8>]) {
        let used = self.len.into_usize();
        let limit = self.capacity.into_usize();
        // SAFETY: staged progress never exceeds the admitted suffix of this vector.
        let spare = unsafe { self.out.spare_capacity_mut().get_unchecked_mut(used..limit) };
        (&mut self.len, spare)
    }
}
// SAFETY: the vector's unchanged length selects the stage's exclusive suffix;
// its staged count advances only after these exact bytes are initialized.
unsafe impl buffer::raw::Prefix for write::Staged<'_, u32> {
    fn prefix(&self) -> (*mut MaybeUninit<u8>, u32) {
        let out: &Vec<u8> = self.out;
        (
            out.as_ptr().wrapping_add(out.len()).cast_mut().cast(),
            self.len,
        )
    }
}

// SAFETY: the retained vector cannot grow or publish during this stage. Its
// admitted suffix is exclusive, isize-bounded and disjoint from the staged count.
unsafe impl buffer::raw::Exclusive for write::Staged<'_, u32> {
    fn as_mut_ptr(&mut self) -> *mut MaybeUninit<u8> {
        self.out.spare_capacity_mut().as_mut_ptr()
    }

    fn len_mut(&mut self) -> &mut u32 {
        &mut self.len
    }

    fn capacity(&self) -> u32 {
        self.capacity
    }
}
