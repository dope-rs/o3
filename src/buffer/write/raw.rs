use std::{
    borrow::BorrowMut,
    marker,
    mem::{self, MaybeUninit},
    num::NonZero,
    ptr, slice,
};

use crate::buffer::{
    self,
    bytes::bounded,
    write,
    write::{consume, spans},
};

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

impl<'a, L, N> Slice<'a, L, N> {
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
    /// The last `width` bytes are initialized and `len` fits the unchanged suffix.
    pub unsafe fn repeat(&mut self, width: NonZero<usize>, len: usize) {
        let old = self.len();
        let start = old - width.get();
        let end = old + len;
        let mut written = old;
        while written < end {
            let copied = (written - start).min(end - written);
            // SAFETY: the initialized source and its unwritten suffix are disjoint;
            // both remain inside this writer's admitted exclusive range.
            unsafe {
                ptr::copy_nonoverlapping(
                    self.base.as_ptr().add(start),
                    self.base.as_ptr().add(written),
                    copied,
                );
            }
            written += copied;
        }
        *self.len.borrow_mut() = N::from_usize(end);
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

impl<L: BorrowMut<N>, N: buffer::raw::Length> write::Sink for Slice<'_, L, N> {
    type Error = consume::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        // SAFETY: this writer retains its disjoint count and bounded suffix.
        unsafe { try_slice(self.spare_parts(), bytes) }
    }

    fn write_slices<const S: usize>(&mut self, slices: [&[u8]; S]) -> Result<(), Self::Error> {
        // SAFETY: checked append initializes the suffix before advancing its count.
        unsafe { try_append(self.spare_parts(), slices) }
    }
}

impl<L: BorrowMut<N>, N: buffer::raw::Length> write::Init for Slice<'_, L, N> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), consume::Error> {
        // SAFETY: checked initialization completes before advancing the count.
        unsafe { try_initialize(self.spare_parts(), source) }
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
    pub fn head(&mut self) -> Slice<'_, &mut usize> {
        // SAFETY: admission retained this parent's entire unpublished suffix.
        let base = unsafe { self.parent.base.add(self.parent.len()) };
        Slice::new_parts(base, &mut self.head_len, self.head)
    }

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

/// Exclusive staged writer over one owner's uninitialized suffix.
#[must_use = "call commit to publish initialized bytes"]
#[repr(C)]
pub struct Spare<'a, const N: usize = 0, T = u32> {
    pub(in crate::buffer) pointer: ptr::NonNull<mem::MaybeUninit<u8>>,
    pub(in crate::buffer) target: &'a mut T,
    pub(in crate::buffer) capacity: u32,
    pub(in crate::buffer) len: u32,
}

impl<'a> Spare<'a> {
    /// # Safety
    /// `spare` is this live owner's exclusive unpublished suffix for `'a`;
    /// `target` counts its initialized prefix and their total length fits `u32`.
    pub unsafe fn from_parts(spare: &'a mut [mem::MaybeUninit<u8>], target: &'a mut u32) -> Self {
        Self {
            capacity: spare.len() as u32,
            pointer: ptr::NonNull::from(spare).cast(),
            target,
            len: 0,
        }
    }

    /// Publishes the largest fitting prefix and leaves the original source's tail.
    pub fn drain(mut self, source: &mut &[u8]) {
        let tail = copy_prefix(buffer::raw::Exclusive::spare_parts(&mut self), *source);
        write::Commit::commit(self);
        *source = tail;
    }

    /// Publishes only when the entire original suffix has been initialized.
    pub fn try_complete(self) -> Result<(), spans::Gap> {
        spans::Gap::check(self.capacity, self.len)?;
        write::Commit::commit(self);
        Ok(())
    }
}

impl<'a> Spare<'a, 0, bounded::Value<Vec<u8>>> {
    /// # Safety
    /// `capacity` fits the original spare and prefix plus capacity fits bounded::MAX.
    pub unsafe fn from_vec(target: &'a mut bounded::Value<Vec<u8>>, capacity: u32) -> Self {
        Self {
            pointer: ptr::NonNull::from(target.0.spare_capacity_mut()).cast(),
            target,
            capacity,
            len: 0,
        }
    }
}

impl<'a, T> Spare<'a, 0, T> {
    pub fn try_tail<const N: usize>(self, minimum: usize) -> Result<Spare<'a, N, T>, Self> {
        let room = (self.capacity - self.len) as usize;
        if N > room || minimum > room - N {
            return Err(self);
        }
        Ok(Spare {
            pointer: self.pointer,
            target: self.target,
            capacity: self.capacity - N as u32,
            len: self.len,
        })
    }
}

impl<'a, const N: usize, T> Spare<'a, N, T> {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    pub fn remaining(&self) -> usize {
        buffer::raw::Exclusive::remaining(self)
    }

    /// # Safety
    /// Advance the count only over initialized bytes within the returned suffix.
    pub unsafe fn spare_parts(&mut self) -> (&mut u32, &mut [mem::MaybeUninit<u8>]) {
        buffer::raw::Exclusive::spare_parts(self)
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        buffer::raw::Exclusive::as_mut_slice(self)
    }

    pub fn fill(&mut self, byte: u8) {
        buffer::raw::Exclusive::fill(self, byte)
    }

    /// Appends the largest source prefix that fits and returns its length.
    pub fn write(&mut self, src: &[u8]) -> usize {
        src.len() - copy_prefix(buffer::raw::Exclusive::spare_parts(self), src).len()
    }

    /// Appends the complete write only if it fits the remaining range and `room`.
    pub fn try_write<const M: usize>(
        &mut self,
        slices: [&[u8]; M],
        room: usize,
    ) -> Result<(), consume::Error> {
        let (len, out) = buffer::raw::Exclusive::spare_parts(self);
        let limit = room.min(out.len());
        // SAFETY: narrowing the original suffix preserves its count and length bound.
        unsafe { try_append((len, &mut out[..limit]), slices) }
    }

    pub fn tail(self, bytes: &[u8; N]) -> Spare<'a, 0, T> {
        // SAFETY: admission retained N exclusive bytes beyond this prefix capacity.
        unsafe {
            self.pointer
                .as_ptr()
                .add(self.len as usize)
                .cast::<u8>()
                .copy_from_nonoverlapping(bytes.as_ptr(), N);
        }
        Spare {
            pointer: self.pointer,
            target: self.target,
            capacity: self.capacity + N as u32,
            len: self.len + N as u32,
        }
    }
}

impl<const N: usize, T> AsRef<[u8]> for Spare<'_, N, T> {
    fn as_ref(&self) -> &[u8] {
        buffer::raw::Prefix::as_slice(self)
    }
}

impl<const N: usize, T> write::Sink for Spare<'_, N, T> {
    type Error = consume::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        // SAFETY: this writer retains its disjoint count and bounded suffix.
        unsafe { try_slice(buffer::raw::Exclusive::spare_parts(self), bytes) }
    }

    fn write_slices<const S: usize>(&mut self, slices: [&[u8]; S]) -> Result<(), Self::Error> {
        // SAFETY: the original owner's bounded suffix and staged count stay disjoint.
        unsafe { try_append(buffer::raw::Exclusive::spare_parts(self), slices) }
    }
}

const _: () = assert!(size_of::<Spare<'static>>() == size_of::<usize>() * 3);
const _: () = assert!(size_of::<Option<Spare<'static>>>() == size_of::<Spare<'static>>());
const _: () = assert!(size_of::<Spare<'static, 16>>() == size_of::<Spare<'static>>());

// SAFETY: Spare retains its original suffix and counts only initialized bytes.
unsafe impl<const N: usize, T> buffer::raw::Prefix for Spare<'_, N, T> {
    fn prefix(&self) -> (*mut mem::MaybeUninit<u8>, u32) {
        (self.pointer.as_ptr(), self.len)
    }
}

// SAFETY: the staged length word is disjoint from the exclusive suffix;
// the original owner's length remains a separate publication target.
unsafe impl<const N: usize, T> buffer::raw::Exclusive for Spare<'_, N, T> {
    fn as_mut_ptr(&mut self) -> *mut mem::MaybeUninit<u8> {
        self.pointer.as_ptr()
    }

    fn len_mut(&mut self) -> &mut u32 {
        &mut self.len
    }

    fn capacity(&self) -> u32 {
        self.capacity
    }
}

fn copy_prefix<'s, L: buffer::raw::Length>(
    (len, out): (&mut L, &mut [mem::MaybeUninit<u8>]),
    src: &'s [u8],
) -> &'s [u8] {
    let copied = out.len().min(src.len());
    let (prefix, tail) = src.split_at(copied);
    out[..copied].write_copy_of_slice(prefix);
    *len = L::from_usize(len.into_usize() + copied);
    tail
}

/// # Safety
/// The original count and exclusive suffix together fit L's domain.
pub(in crate::buffer) unsafe fn try_append<L: buffer::raw::Length, const N: usize>(
    (len, out): (&mut L, &mut [mem::MaybeUninit<u8>]),
    slices: [&[u8]; N],
) -> Result<(), consume::Error> {
    use buffer::raw::Transfer as _;

    let added = consume::Error::checked_end(0, out.len(), &slices)?;
    // SAFETY: every fragment fits this exclusive suffix before the first copy.
    unsafe { slices.copy_to(out.as_mut_ptr().cast()) };
    *len = L::from_usize(len.into_usize() + added);
    Ok(())
}

/// # Safety
/// The original count and exclusive suffix together fit L's domain.
pub(in crate::buffer) unsafe fn try_initialize<
    L: buffer::raw::Length,
    I: buffer::raw::Initializer,
>(
    (len, out): (&mut L, &mut [mem::MaybeUninit<u8>]),
    source: I,
) -> Result<(), consume::Error> {
    let added = source.len();
    consume::Error::check(added, out.len())?;
    // SAFETY: the exclusive suffix admits the initializer's exact stable length.
    unsafe { source.initialize(slice::from_raw_parts_mut(out.as_mut_ptr(), added)) };
    *len = L::from_usize(len.into_usize() + added);
    Ok(())
}

/// # Safety
/// The original count and exclusive suffix together fit L's domain.
pub(in crate::buffer) unsafe fn try_slice<L: buffer::raw::Length>(
    (len, out): (&mut L, &mut [mem::MaybeUninit<u8>]),
    source: &[u8],
) -> Result<(), consume::Error> {
    use buffer::raw::Transfer as _;

    consume::Error::check(source.len(), out.len())?;
    // SAFETY: the complete source fits the original exclusive suffix.
    unsafe { source.copy_to(out.as_mut_ptr().cast()) };
    *len = L::from_usize(len.into_usize() + source.len());
    Ok(())
}
