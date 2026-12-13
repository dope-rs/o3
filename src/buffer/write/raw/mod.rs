use std::{
    borrow::BorrowMut,
    marker::PhantomData,
    mem::{MaybeUninit, take},
    ptr,
};

use crate::{
    alloc,
    base::{marker::ThreadBound, num::bounded},
    buffer::{
        self,
        bytes::bounded::{MAX, Value},
        write::consume,
    },
};

mod batch;
mod cursor;
mod grant;
mod secret;
mod slice;
mod spare;

pub use batch::Batch;
pub use cursor::Cursor;
pub use grant::Grant;
pub use secret::Secret;
pub use slice::Slice;
pub(in crate::buffer) use slice::Writer;
pub(in crate::buffer) use spare::Capacity;
pub use spare::Spare;

pub struct Entries<T> {
    count: u8,
    limit: u8,
    records: PhantomData<(T, ThreadBound)>,
}

#[repr(transparent)]
pub struct Footer<T> {
    bytes: Vec<u8>,
    records: PhantomData<(T, ThreadBound)>,
}

impl<'a, T: Copy> Batch<'a, Entries<T>> {
    pub fn try_footer(
        bytes: &'a mut Vec<u8>,
        prefix: bounded::raw::U32<0, { MAX as u32 }>,
        limit: u8,
    ) -> Result<Self, (alloc::Error, usize)> {
        let required = prefix
            .into_usize()
            .saturating_add(Footer::<T>::extent(limit));
        if bytes.capacity() < required {
            drop(take(bytes));
            *bytes = alloc::Global
                .try_vec(required)
                .map_err(|error| (error, required))?;
        }
        let entries = Entries {
            count: 0,
            limit,
            records: PhantomData,
        };
        Ok(Self::from_parts(bytes, prefix.get(), entries))
    }

    pub fn try_record(&mut self, value: T) -> Result<(), T> {
        if self.meta.count == self.meta.limit {
            return Err(value);
        }
        self.meta.count += 1;
        let bytes = &mut *self.stage.out;
        let offset = Footer::<T>::offset(bytes, self.meta.count);
        unsafe {
            bytes
                .as_mut_ptr()
                .add(offset)
                .cast::<T>()
                .write_unaligned(value)
        };
        Ok(())
    }

    pub fn finish(self) -> Value<Footer<T>> {
        let (mut bytes, entries) = self.into_parts();
        let count = Footer::<T>::offset(&bytes, 0);
        unsafe { bytes.as_mut_ptr().add(count).write(entries.count) };
        Value(Footer {
            bytes,
            records: entries.records,
        })
    }
}

impl<T: Copy> Footer<T> {
    pub const fn extent(limit: u8) -> usize {
        size_of::<T>()
            .saturating_mul(limit as usize)
            .saturating_add(1)
    }

    fn offset(bytes: &Vec<u8>, count: u8) -> usize {
        bytes.capacity() - Self::extent(count)
    }

    pub fn records(&self) -> impl ExactSizeIterator<Item = T> + '_ {
        let bytes = &self.bytes;
        let count = unsafe { bytes.as_ptr().add(Self::offset(bytes, 0)).read() };
        (0..count).map(move |index| {
            let offset = Self::offset(bytes, index + 1);
            unsafe { bytes.as_ptr().add(offset).cast::<T>().read_unaligned() }
        })
    }

    pub fn into_inner(self) -> Vec<u8> {
        self.bytes
    }
}

impl<T> AsRef<[u8]> for Footer<T> {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl<T> AsMut<[u8]> for Footer<T> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

impl<T> buffer::Residency for Footer<T> {
    fn resident(&self) -> usize {
        self.bytes.capacity()
    }
}

unsafe impl<T> buffer::raw::Source for Footer<T> {}
unsafe impl<T> buffer::raw::Mutable for Footer<T> {}

const _: () = assert!(size_of::<Footer<()>>() == size_of::<Vec<u8>>());

pub trait Pad {
    fn remaining(&mut self) -> usize;
    fn try_pad(&mut self, byte: u8, count: usize) -> Result<(), consume::Error>;
}

pub(super) fn advance<L: buffer::raw::Length>(len: &mut L, count: usize) {
    *len = L::from_usize(len.into_usize() + count);
}

impl<W: Writer> Pad for W {
    fn remaining(&mut self) -> usize {
        self.parts().1.len()
    }

    fn try_pad(&mut self, byte: u8, count: usize) -> Result<(), consume::Error> {
        let (len, mut spare) = self.parts();
        consume::Error::take_mut(&mut spare, count)?.fill(MaybeUninit::new(byte));
        advance(len, count);
        Ok(())
    }
}

pub(in crate::buffer) fn spare<'a>(
    (target, bytes): (&'a mut u32, &'a mut [MaybeUninit<u8>]),
) -> Spare<'a> {
    let capacity = bytes.len() as u32;
    Spare::new(ptr::NonNull::from(bytes).cast(), target, capacity, 0)
}

#[must_use = "commit the initialized header and body together"]
pub struct Header<'a, const N: usize> {
    head: &'a mut [MaybeUninit<u8>; N],
    body: Spare<'a>,
}

impl<'a, const N: usize> Header<'a, N> {
    pub fn try_new(out: &'a mut Spare<'_>) -> Result<Self, consume::Error> {
        let (target, bytes) = buffer::raw::Exclusive::spare_parts(out);
        Ok(Self::split(target, consume::Error::take_chunk(bytes)?))
    }

    /// # Safety
    /// The caller has admitted `N` bytes in this writer's remaining suffix.
    pub unsafe fn new(out: &'a mut Spare<'_>) -> Self {
        let (target, bytes) = buffer::raw::Exclusive::spare_parts(out);
        // SAFETY: admission supplies the fixed initialized-or-uninitialized header width.
        let (head, body) = unsafe { bytes.split_at_mut_unchecked(N) };
        // SAFETY: head has exactly N elements and retains their exclusive loan.
        let head = unsafe { &mut *head.as_mut_ptr().cast() };
        Self::split(target, (head, body))
    }

    fn split(
        target: &'a mut u32,
        (head, body): (&'a mut [MaybeUninit<u8>; N], &'a mut [MaybeUninit<u8>]),
    ) -> Self {
        Self {
            head,
            body: spare((target, body)),
        }
    }

    pub fn spare(&mut self) -> Spare<'_> {
        super::SpareExt::spare(&mut self.body)
    }

    pub fn commit(self, bytes: [u8; N]) {
        self.head.write_copy_of_slice(&bytes);
        *self.body.target += N as u32 + self.body.len;
    }
}

/// An unpublished suffix retained by its original writer.
pub struct Stage<'writer, 'target, L = usize, N = usize> {
    parent: &'writer mut Slice<'target, L, N>,
    len: usize,
    room: usize,
}

impl<'w, 'a, L: BorrowMut<N>, N: buffer::raw::Length> Stage<'w, 'a, L, N> {
    pub fn try_split(mut self, width: usize) -> Result<super::Split<'w, 'a, L, N>, consume::Error> {
        let capacity = self.room;
        consume::Error::check(width, capacity - self.len)?;
        self.room = self.len + width;
        Ok(super::Split {
            head: self,
            capacity,
            written: 0,
        })
    }

    pub fn body(&mut self) -> Slice<'_, &mut usize> {
        let base = ptr::NonNull::from(self.parent.parts().1).cast();
        slice::new_parts(base, &mut self.len, self.room)
    }

    pub fn compact(split: super::Split<'w, 'a, L, N>) {
        let start = split.head.room;
        if split.written != 0 && split.head.len != start {
            let (_, out) = split.head.parent.parts();
            out.copy_within(start..start + split.written, split.head.len);
        }
        finish(split);
    }

    pub fn commit(self) {
        advance(self.parent.len.borrow_mut(), self.len);
    }
}

const _: () = assert!(size_of::<Stage<'_, '_>>() == 3 * size_of::<usize>());

pub(super) fn body<'a, L: BorrowMut<N>, N: buffer::raw::Length>(
    split: &'a mut super::Split<'_, '_, L, N>,
) -> Slice<'a, &'a mut usize> {
    let offset = split.head.room;
    let base = ptr::NonNull::from(split.head.parent.parts().1).cast::<u8>();
    // SAFETY: the split admitted the head within this exclusive suffix, including its end.
    let body = unsafe { base.add(offset) };
    slice::new_parts(body, &mut split.written, split.capacity - offset)
}

fn finish<L: BorrowMut<N>, N: buffer::raw::Length>(mut split: super::Split<'_, '_, L, N>) {
    split.head.room = split.capacity;
    split.head.len += split.written;
    split.head.commit();
}

pub(super) fn try_commit<L: BorrowMut<N>, N: buffer::raw::Length>(
    split: super::Split<'_, '_, L, N>,
) -> Result<(), consume::Error> {
    consume::Error::check(split.head.room, split.head.len)?;
    finish(split);
    Ok(())
}

pub(in crate::buffer) unsafe fn publish<
    L: buffer::raw::Length,
    T: buffer::raw::Transfer + ?Sized,
>(
    (len, target): (&mut L, *mut u8),
    source: &T,
    end: usize,
) {
    unsafe { source.copy_to(target) };
    *len = L::from_usize(end);
}

pub(in crate::buffer) unsafe fn fill<
    const LEFT: usize,
    const MAX: usize,
    const NEXT: usize,
    L: buffer::raw::Length,
>(
    (len, target): (&mut L, *mut u8),
    source: Value<&[u8], MAX>,
) -> *mut [u8] {
    const { assert!(MAX <= LEFT && NEXT == LEFT - MAX) }
    let bytes = source.as_slice();
    let end = len.into_usize() + bytes.len();
    unsafe { publish((len, target), bytes, end) };
    ptr::slice_from_raw_parts_mut(target, bytes.len())
}
