use std::{
    mem,
    num::NonZero,
    ptr,
    slice::{from_raw_parts_mut, from_ref},
};

pub use array::Array;
pub use reserved::Reserved;
pub use slice::{Slice, Split, Stage};
pub use staged::Staged;
use staged::publish_suffix;

use crate::{
    alloc,
    alloc::VecExt as _,
    buffer::{self, write},
};

/// A destination whose individual writes append completely or not at all.
pub trait Sink {
    type Error;

    fn write_byte(&mut self, byte: u8) -> Result<(), Self::Error> {
        self.write_slice(from_ref(&byte))
    }

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.write_slices([bytes])
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error>;
}

pub trait Init: Sink {
    /// Initializes one complete source after capacity admission. A shortfall
    /// leaves the destination unchanged and does not call the initializer.
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error>;
}

fn write_prefix<'s, L: buffer::raw::Length>(
    (len, out): (&mut L, &mut [mem::MaybeUninit<u8>]),
    src: &'s [u8],
) -> &'s [u8] {
    let copied = out.len().min(src.len());
    let (prefix, tail) = src.split_at(copied);
    out[..copied].write_copy_of_slice(prefix);
    *len = L::from_usize(len.into_usize() + copied);
    tail
}

pub(in crate::buffer) fn try_append<L: buffer::raw::Length, const N: usize>(
    (len, out): (&mut L, &mut [mem::MaybeUninit<u8>]),
    slices: [&[u8]; N],
) -> Result<(), consume::Error> {
    use buffer::raw::SliceExt as _;

    let added = consume::Error::checked_end(0, out.len(), &slices)?;
    // SAFETY: every fragment fits this exclusive suffix before the first copy.
    unsafe { slices.copy_to(out.as_mut_ptr().cast()) };
    *len = L::from_usize(len.into_usize() + added);
    Ok(())
}

pub(in crate::buffer) fn try_initialize<L: buffer::raw::Length, I: buffer::raw::Initializer>(
    (len, out): (&mut L, &mut [mem::MaybeUninit<u8>]),
    source: I,
) -> Result<(), consume::Error> {
    let added = source.len();
    consume::Error::check(added, out.len())?;
    // SAFETY: the exclusive suffix admits the initializer's exact stable length.
    unsafe { source.initialize(out.as_mut_ptr()) };
    *len = L::from_usize(len.into_usize() + added);
    Ok(())
}

/// Copies exactly `source` into an empty owner, returning that owner on either outcome.
/// Rejects its existing prefix before writing, or propagates the exact write failure.
pub fn try_copy<S: buffer::raw::Source + Sink>(
    mut target: S,
    source: &[u8],
) -> Result<S, (S, CopyError<S::Error>)> {
    if let Some(len) = NonZero::new(target.as_ref().len()) {
        return Err((target, CopyError::Prefix(len)));
    }
    if let Err(error) = target.write_slice(source) {
        return Err((target, CopyError::Write(error)));
    }
    Ok(target)
}

/// Failure to copy an exact source into an empty destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError<E> {
    Prefix(NonZero<usize>),
    Write(E),
}

impl Sink for Vec<u8> {
    type Error = alloc::Error;

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        use buffer::raw::SliceExt as _;

        let len = slices
            .iter()
            .try_fold(0usize, |len, slice| len.checked_add(slice.len()))
            .ok_or(alloc::Error::Overflow)?;
        alloc::VecExt::try_reserve(self, len)?;
        let start = self.len();
        // SAFETY: successful admission retains room for every original disjoint source.
        unsafe { slices.copy_to(self.as_mut_ptr().add(start)) };
        // SAFETY: every admitted source initialized its exact reserved suffix.
        unsafe { publish_suffix(self, len) };
        Ok(())
    }
}

mod array;
pub mod consume;
pub mod edit;
mod reserved;
mod slice;
pub mod spans;
mod staged;

/// Appends to one vector without exposing or removing its existing prefix.
#[derive(Debug)]
pub struct Append<'a> {
    out: &'a mut Vec<u8>,
    start: usize,
}

impl<'a> Append<'a> {
    pub fn new(out: &'a mut Vec<u8>) -> Self {
        let start = out.len();
        Self { out, start }
    }

    pub fn append(&mut self) -> Append<'_> {
        Append::new(self.out)
    }

    /// Retains the owner and starts a new append at its current end.
    pub fn into_append(self) -> Self {
        Self::new(self.out)
    }

    pub fn try_fill(&mut self, len: usize, byte: u8) -> Result<(), alloc::Error> {
        crate::alloc::VecExt::try_reserve(self.out, len)?;
        // SAFETY: admission retains this exact exclusive suffix before writing it.
        unsafe {
            self.out
                .as_mut_ptr()
                .add(self.out.len())
                .write_bytes(byte, len)
        };
        // SAFETY: the complete admitted suffix is initialized above.
        unsafe { publish_suffix(self.out, len) };
        Ok(())
    }

    pub fn try_grow(&mut self, added: usize) -> Result<(), alloc::Error> {
        self.out.try_grow(added)
    }

    pub fn len(&self) -> usize {
        self.out.len() - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.out.len() == self.start
    }

    pub fn start(&self) -> usize {
        self.start
    }

    pub fn into_mut(self) -> &'a mut [u8] {
        // SAFETY: this exclusive append retains its original initialized prefix.
        unsafe { buffer::raw::range_mut(self.out.as_mut_ptr(), self.start, self.len()) }
    }

    pub fn rollback(self) {
        self.out.truncate(self.start);
    }
}

impl Sink for Append<'_> {
    type Error = alloc::Error;

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        self.out.write_slices(slices)
    }
}

impl Init for Append<'_> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        let added = source.len();
        alloc::VecExt::try_reserve(self.out, added)?;
        let start = self.out.len();
        // SAFETY: admission retains this initializer's exact exclusive suffix.
        unsafe { source.initialize(self.out.as_mut_ptr().add(start).cast()) };
        // SAFETY: the initializer wrote the complete admitted suffix.
        unsafe { publish_suffix(self.out, added) };
        Ok(())
    }
}

impl AsRef<[u8]> for Append<'_> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: this exclusive owner only appends; rollback consumes it and
        // nested appends cannot remove this owner's prefix or remain borrowed.
        unsafe { buffer::raw::range(self.out.as_ptr(), self.start, self.len()) }
    }
}

impl AsMut<[u8]> for Append<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: only this append's initialized suffix is exposed, never its prefix.
        unsafe { buffer::raw::range_mut(self.out.as_mut_ptr(), self.start, self.len()) }
    }
}

const _: () = {
    assert!(mem::size_of::<Append<'static>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Append<'static>>>() == mem::size_of::<Append<'static>>());
    assert!(!mem::needs_drop::<Append<'static>>());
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
        let tail = write_prefix(buffer::raw::Exclusive::spare_parts(&mut self), *source);
        self.commit();
        *source = tail;
    }

    /// Publishes only when the entire original suffix has been initialized.
    pub fn try_complete(self) -> Result<(), spans::Gap> {
        spans::Gap::check(self.capacity, self.len)?;
        self.commit();
        Ok(())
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

/// Publishes one initialized writer into its original target.
pub trait Commit: Sized {
    fn commit(out: Spare<'_, 0, Self>);
}

impl<T: Commit> Spare<'_, 0, T> {
    /// Publishes this writer's initialized prefix exactly once.
    pub fn commit(self) {
        T::commit(self);
    }
}

impl Commit for u32 {
    fn commit(out: Spare<'_, 0, Self>) {
        *out.target += out.len;
    }
}

impl Commit for buffer::bytes::bounded::Value<Vec<u8>> {
    fn commit(out: Spare<'_, 0, Self>) {
        let target = &mut out.target.0;
        // SAFETY: the issuer admitted this same vector's final extent and capacity;
        // exclusive ownership retained its prefix while this suffix was initialized.
        unsafe { target.set_len(target.len() + out.len as usize) };
    }
}

impl<'a, const N: usize, T> Spare<'a, N, T> {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    #[inline]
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
        src.len() - write_prefix(buffer::raw::Exclusive::spare_parts(self), src).len()
    }

    /// Appends the complete write only if it fits the remaining range and `room`.
    pub fn try_write_slices<const M: usize>(&mut self, slices: [&[u8]; M], room: usize) -> bool {
        let (len, out) = buffer::raw::Exclusive::spare_parts(self);
        let limit = room.min(out.len());
        write::try_append((len, &mut out[..limit]), slices).is_ok()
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

    fn write_slices<const S: usize>(&mut self, slices: [&[u8]; S]) -> Result<(), Self::Error> {
        try_append(buffer::raw::Exclusive::spare_parts(self), slices)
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

/// Owners whose exclusive unpublished suffix starts one staged writer.
pub trait SpareExt: Sized {
    /// Starts a staged writer over this owner's unpublished suffix.
    fn spare(&mut self) -> Spare<'_>;

    /// Stages the initialized prefix of `N` bytes at `offset` for editing.
    fn try_prefix<const N: usize>(
        &mut self,
        offset: usize,
    ) -> Result<edit::Edit<'_, N>, edit::Error>;
}

impl<T: buffer::raw::Exclusive> SpareExt for T {
    fn spare(&mut self) -> Spare<'_> {
        let (len, spare) = buffer::raw::Exclusive::spare_parts(self);
        // SAFETY: the owner retains both parts of its own exclusive suffix, and
        // its u32 capacity bounds their combined initialized length.
        unsafe { Spare::from_parts(spare, len) }
    }

    fn try_prefix<const N: usize>(
        &mut self,
        offset: usize,
    ) -> Result<edit::Edit<'_, N>, edit::Error> {
        let capacity = buffer::raw::Exclusive::capacity(self);
        let pointer = buffer::raw::Exclusive::as_mut_ptr(self);
        let len = buffer::raw::Exclusive::len_mut(self);
        let used = *len as usize;
        if offset > used || N > used - offset {
            return Err(edit::Error::new(offset, N, used));
        }
        // SAFETY: admission selected an initialized array; this owner retains
        // it exclusively and the unpublished suffix is disjoint from it.
        let (prefix, spare) = unsafe {
            (
                &mut *pointer.add(offset).cast::<[u8; N]>(),
                from_raw_parts_mut(pointer.add(used), capacity as usize - used),
            )
        };
        // SAFETY: the same owner provides this spare suffix and length word.
        let spare = unsafe { Spare::from_parts(spare, len) };
        Ok(edit::Edit::new(prefix, spare))
    }
}
