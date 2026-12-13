use crate::buffer::{
    self,
    pool::{Span, Width, owners},
    write,
    write::{Fill, consume, sealed::try_append},
};
use std::{
    borrow::Borrow,
    mem,
    ptr::{self, NonNull},
    slice,
};

/// Exclusive staged writer over one owner's uninitialized suffix.
#[must_use = "call commit to publish initialized bytes"]
#[repr(C)]
pub struct Spare<'a, const N: usize = 0, T = u32, C = u32> {
    pub(in crate::buffer) pointer: NonNull<mem::MaybeUninit<u8>>,
    pub(in crate::buffer) target: &'a mut T,
    pub(in crate::buffer) capacity: C,
    pub(in crate::buffer) len: u32,
}

impl<'a, const N: usize, T, C> Spare<'a, N, T, C> {
    pub(super) fn new(
        pointer: NonNull<mem::MaybeUninit<u8>>,
        target: &'a mut T,
        capacity: C,
        len: u32,
    ) -> Self {
        Self {
            pointer,
            target,
            capacity,
            len,
        }
    }
}

pub(in crate::buffer) struct Capacity<const CAPACITY: usize>;

impl<const CAPACITY: usize> Capacity<CAPACITY> {
    pub(in crate::buffer) fn overwrite<M>(
        out: &mut Span<owners::Plain<Width<CAPACITY>>, M>,
    ) -> Spare<'_, 0, mem::MaybeUninit<u32>, Self> {
        let pointer = buffer::raw::Exclusive::as_mut_ptr(out);
        let len = buffer::raw::Exclusive::len_mut(out);
        *len = 0;
        // SAFETY: the exclusive owner lends its stable allocation and disjoint count.
        let (pointer, target) = unsafe {
            (
                ptr::NonNull::new_unchecked(pointer),
                &mut *ptr::from_mut(len).cast(),
            )
        };
        Spare::new(pointer, target, Self, 0)
    }
}

impl<const CAPACITY: usize> Borrow<u32> for Capacity<CAPACITY> {
    fn borrow(&self) -> &u32 {
        &(CAPACITY as u32)
    }
}

impl<'a> Spare<'a> {
    pub fn from_parts(spare: &'a mut [mem::MaybeUninit<u8>], target: &'a mut u32) -> Self {
        let room = (u32::MAX - *target) as usize;
        let capacity = spare.len().min(room) as u32;
        Self::new(NonNull::from(spare).cast(), target, capacity, 0)
    }

    /// Publishes the largest fitting prefix and reports whether the suffix is full.
    pub fn drain(mut self, source: &mut &[u8]) -> Fill {
        let mut written = *self.target + self.len;
        let (_, out) = buffer::raw::Exclusive::spare_parts(&mut self);
        let fill = if source.len() >= out.len() {
            Fill::Full
        } else {
            Fill::Partial
        };
        *source = copy_prefix((&mut written, out), source);
        *self.target = written;
        fill
    }

    /// Publishes only when the entire original suffix has been initialized.
    pub fn try_complete(self) -> Result<(), consume::Error<u32>> {
        consume::Error::check(self.capacity, self.len)?;
        write::Commit::commit(self);
        Ok(())
    }
}

impl<'a, C: Borrow<u32>> Spare<'a, 0, mem::MaybeUninit<u32>, C> {
    pub fn commit_slice(self) -> &'a [u8] {
        self.target.write(self.len);
        // SAFETY: the exclusive owner retains this newly published prefix for 'a.
        unsafe { slice::from_raw_parts(self.pointer.cast().as_ptr(), self.len as usize) }
    }
}

impl<'a, T> Spare<'a, 0, T> {
    pub fn try_tail<const N: usize>(self, minimum: usize) -> Result<Spare<'a, N, T>, Self> {
        let room = (self.capacity - self.len) as usize;
        if N > room || minimum > room - N {
            return Err(self);
        }
        let capacity = self.capacity - N as u32;
        Ok(Spare::new(self.pointer, self.target, capacity, self.len))
    }
}

impl<const N: usize, T, C: Borrow<u32>> Spare<'_, N, T, C> {
    pub fn slice(&mut self) -> super::Slice<'_, &mut u32, u32> {
        use crate::buffer::write::raw::slice::new_parts;
        new_parts(
            self.pointer.cast(),
            &mut self.len,
            *self.capacity.borrow() as usize,
        )
    }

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
    /// Preserve previously initialized backing and advance the count only over initialized bytes within the returned suffix.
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
}

impl<'a, const N: usize, T> Spare<'a, N, T> {
    pub fn tail(self, bytes: &[u8; N]) -> Spare<'a, 0, T> {
        // SAFETY: admission retained N exclusive bytes beyond this prefix capacity.
        unsafe {
            self.pointer
                .as_ptr()
                .add(self.len as usize)
                .cast::<u8>()
                .copy_from_nonoverlapping(bytes.as_ptr(), N);
        }
        let capacity = self.capacity + N as u32;
        let len = self.len + N as u32;
        Spare::new(self.pointer, self.target, capacity, len)
    }
}

impl<const N: usize, T, C> AsRef<[u8]> for Spare<'_, N, T, C> {
    fn as_ref(&self) -> &[u8] {
        buffer::raw::Prefix::as_slice(self)
    }
}

const _: () = assert!(size_of::<Spare<'static>>() == size_of::<usize>() * 3);
const _: () = assert!(size_of::<Option<Spare<'static>>>() == size_of::<Spare<'static>>());
const _: () = assert!(size_of::<Spare<'static, 16>>() == size_of::<Spare<'static>>());

// SAFETY: Spare retains its original suffix and counts only initialized bytes.
unsafe impl<const N: usize, T, C> buffer::raw::Prefix for Spare<'_, N, T, C> {
    fn prefix(&self) -> (*mut mem::MaybeUninit<u8>, u32) {
        (self.pointer.as_ptr(), self.len)
    }
}

// SAFETY: the staged length word is disjoint from the exclusive suffix;
// the original owner's length remains a separate publication target.
unsafe impl<const N: usize, T, C: Borrow<u32>> buffer::raw::Exclusive for Spare<'_, N, T, C> {
    fn as_mut_ptr(&mut self) -> *mut mem::MaybeUninit<u8> {
        self.pointer.as_ptr()
    }

    fn len_mut(&mut self) -> &mut u32 {
        &mut self.len
    }

    fn capacity(&self) -> u32 {
        *self.capacity.borrow()
    }
}

fn copy_prefix<'s, L: buffer::raw::Length>(
    (len, out): (&mut L, &mut [mem::MaybeUninit<u8>]),
    src: &'s [u8],
) -> &'s [u8] {
    let copied = out.len().min(src.len());
    let (prefix, tail) = src.split_at(copied);
    out[..copied].write_copy_of_slice(prefix);
    super::advance(len, copied);
    tail
}
