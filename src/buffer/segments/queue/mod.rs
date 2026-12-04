//! Exact-capacity retained segment queues.
use std::{mem, num::NonZero, ops};

use crate::{
    buffer::{self, hold, is_within, segments, storage, write::consume},
    depot::{self, capacity},
};

mod fifo;
pub use fifo::Fifo;

/// Exact metadata or payload-copy failure while retaining bounded owners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetainError {
    Segments(segments::Error),
    Copy(hold::CopyError),
}

impl From<segments::Error> for RetainError {
    fn from(cause: segments::Error) -> Self {
        Self::Segments(cause)
    }
}

/// Exact byte and segment bounds for a fixed segment queue.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    bytes: capacity::Count,
    segments: capacity::Count,
}

impl Capacity {
    #[must_use]
    pub const fn new(bytes: capacity::Count, segments: capacity::Count) -> Self {
        Self { bytes, segments }
    }

    #[must_use]
    pub const fn bytes(self) -> capacity::Count {
        self.bytes
    }

    #[must_use]
    pub const fn segments(self) -> capacity::Count {
        self.segments
    }
}

const _: () = assert!(mem::size_of::<Capacity>() == mem::size_of::<u64>());

/// A validated prefix retaining its exclusive owner through inspection and commit.
#[must_use]
pub struct Drain<'a, T> {
    target: &'a mut T,
    amount: usize,
}

impl<'a, T: consume::Consume> Drain<'a, T> {
    pub fn try_new(target: &'a mut T, amount: usize) -> Result<Self, consume::Error> {
        consume::Error::check(amount, target.remaining())?;
        Ok(Self { target, amount })
    }
}

impl<T: buffer::raw::Segment> Drain<'_, Fifo<T>> {
    pub fn commit(self) {
        let queue = self.target;
        queue.len -= self.amount as u32;
        let mut left = NonZero::new(self.amount);
        while let Some(amount) = left {
            // SAFETY: Drain retains the admitted byte prefix and exclusive
            // owner. Positive remaining bytes prove this initialized front.
            let mut front = unsafe { depot::raw::RingEdit::front_raw(&mut queue.owners) };
            let owner = front.get_mut();
            if let Some(tail) = owner.tail(amount.get()) {
                tail.commit();
                return;
            }
            left = NonZero::new(amount.get() - owner.len().get());
            front.discard();
        }
    }
}

impl<T> AsRef<T> for Drain<'_, T> {
    fn as_ref(&self) -> &T {
        self.target
    }
}

const _: () = {
    assert!(mem::size_of::<Fifo<u64>>() == 4 * mem::size_of::<u64>());
    assert!(mem::size_of::<Option<Fifo<u64>>>() == mem::size_of::<Fifo<u64>>());
};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Bytes {
        requested: NonZero<usize>,
        available: usize,
    },
    Segments {
        capacity: usize,
    },
}

const _: () = assert!(size_of::<Error>() == 2 * size_of::<usize>());

pub struct Cursor<'a, T> {
    queue: &'a Fifo<T>,
    pub(in crate::buffer::segments) segment: u32,
    pub(in crate::buffer::segments) start: u32,
}

impl<'a, T> Cursor<'a, T> {
    const fn new(queue: &'a Fifo<T>) -> Self {
        Self {
            queue,
            segment: 0,
            start: 0,
        }
    }

    fn end(&self, offset: usize, len: usize) -> Result<u32, Bounds> {
        let floor = self.start as usize;
        let ceiling = self.queue.len();
        if offset < floor || offset > ceiling || len > ceiling - offset {
            return Err(Bounds {
                offset,
                amount: len,
                floor,
                ceiling,
            });
        }
        Ok((offset + len) as u32)
    }
}

/// Monotonic physical position tied to the queue it indexes.
impl<T> Cursor<'_, T> {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub const fn len(&self) -> usize {
        self.queue.len()
    }
}

impl<'a, T: buffer::raw::Segment> Cursor<'a, T> {
    pub fn seek(&mut self, offset: usize) -> Result<(), Bounds> {
        let offset = self.end(offset, 0)?;
        // SAFETY: admission retains this cursor and its inclusive queue bounds.
        *self = unsafe { self.at(offset) };
        Ok(())
    }

    /// # Safety
    /// `offset` is between this cursor's start and its queue's byte length, inclusive.
    pub(in crate::buffer::segments) unsafe fn at(&self, offset: u32) -> Self {
        if offset as usize == self.len() {
            return Self {
                queue: self.queue,
                segment: self.queue.segments() as u32,
                start: offset,
            };
        }
        let mut location = Self { ..*self };
        // SAFETY: this admitted offset is below the queue end.
        unsafe { location.locate(offset) };
        location
    }

    /// # Safety
    /// `offset` is at least this cursor's start and below this queue's byte length.
    unsafe fn locate(&mut self, offset: u32) -> &'a [u8] {
        let (first, second) = self.queue.owners.as_slices();
        let mut segment = self.segment;
        let mut start = self.start;
        loop {
            let index = segment as usize;
            // SAFETY: the unchanged queue's exact totals and positive remaining
            // range prove a live item until the containing segment is reached.
            let owner = unsafe {
                if index < first.len() {
                    first.get_unchecked(index)
                } else {
                    second.get_unchecked(index - first.len())
                }
            };
            let bytes = owner.chunk();
            let end = start + bytes.len().get() as u32;
            if offset < end {
                self.segment = segment;
                self.start = start;
                // SAFETY: offset lies in this owner's initialized bytes.
                return unsafe { bytes.bytes().get_unchecked((offset - start) as usize..) };
            }
            segment += 1;
            start = end;
        }
    }
}

const _: () = assert!(mem::size_of::<Cursor<'static, u64>>() == 2 * mem::size_of::<u64>());

/// An exact array-sized range retaining its immutable queue owner.
pub struct Array<'a, T, const N: usize> {
    source: Iter<'a, T>,
}

impl<'a, T: buffer::raw::Segment, const N: usize> Array<'a, T, N> {
    /// Validates an exact array-sized range against this cursor without advancing it.
    /// The result retains the queue borrow, independently of the cursor borrow.
    pub fn try_new(location: &Cursor<'a, T>, offset: usize) -> Result<Self, Bounds> {
        let end = location.end(offset, N)?;
        Ok(Self {
            source: Iter {
                location: Cursor { ..*location },
                start: offset as u32,
                end,
            },
        })
    }

    pub fn contiguous(&mut self) -> Option<&'a [u8; N]> {
        if N == 0 {
            return Some(&[0; N]);
        }
        // SAFETY: this range retains N > 0 bytes at the admitted start.
        unsafe { self.source.location.locate(self.source.start) }.first_chunk()
    }

    /// Copies into the array whose size was proved at construction.
    pub fn copy(self, target: &mut [u8; N]) {
        // SAFETY: admission retains exactly N immutable source bytes,
        // disjoint from this exclusive destination of the same length.
        unsafe { buffer::raw::IteratorExt::copy_to(self.source, target.as_mut_ptr()) };
    }
}

const _: () = assert!(size_of::<Array<'static, (), 9>>() == 3 * size_of::<usize>());

/// Allocation-free iterator over the physical fragments of one queue slice.
pub struct Iter<'a, T> {
    location: Cursor<'a, T>,
    start: u32,
    end: u32,
}

// SAFETY: the queue stays immutably borrowed and each transition consumes its exact byte count.
unsafe impl<'a, T: buffer::raw::Segment> buffer::raw::Scatter<'a> for Iter<'a, T> {
    fn remaining(&self) -> usize {
        (self.end - self.start) as usize
    }

    unsafe fn advance<const MAX: usize>(
        &mut self,
        cap: NonZero<usize>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        // SAFETY: positive remaining bytes place start inside the retained queue.
        let suffix = unsafe { self.location.locate(self.start) };
        let len = suffix.len().min(cap.get());
        self.start += len as u32;
        if len == suffix.len() {
            self.location.segment += 1;
            self.location.start = self.start;
        }
        // SAFETY: suffix is nonempty and 0 < len <= cap <= MAX.
        unsafe { buffer::raw::Chunk::new(suffix.get_unchecked(..len)) }
    }
}

impl<'a, T: buffer::raw::Segment> Iterator for Iter<'a, T> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        let left = NonZero::new(buffer::raw::Scatter::remaining(self))?;
        // SAFETY: this positive extent fits usize::MAX.
        Some(unsafe { buffer::raw::Scatter::advance::<{ usize::MAX }>(self, left) }.bytes())
    }
}

const _: () = assert!(mem::size_of::<Iter<'static, u64>>() == 3 * mem::size_of::<u64>());

/// A validated logical byte range tied to its immutable queue owner.
pub struct Slice<'a, T> {
    pub(in crate::buffer::segments) queue: &'a Fifo<T>,
    pub(in crate::buffer::segments) start: u32,
    pub(in crate::buffer::segments) end: u32,
}

impl<T> Clone for Slice<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Slice<'_, T> {}

impl<'a, T> Slice<'a, T> {
    #[must_use]
    pub const fn len(&self) -> usize {
        (self.end - self.start) as usize
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.start == self.end
    }

    #[must_use]
    pub fn get(&self, range: ops::Range<usize>) -> Option<Self> {
        if !is_within(&range, self.len()) {
            return None;
        }
        Some(Self {
            queue: self.queue,
            start: self.start + range.start as u32,
            end: self.start + range.end as u32,
        })
    }

    #[must_use]
    pub fn contiguous(&self) -> Option<&'a [u8]>
    where
        T: buffer::raw::Segment,
    {
        if self.is_empty() {
            return Some(&[]);
        }
        // SAFETY: this nonempty range starts within the retained queue.
        unsafe { self.queue.cursor().locate(self.start) }.get(..self.len())
    }

    #[must_use]
    pub const fn fragments(self) -> Iter<'a, T> {
        Iter {
            location: Cursor::new(self.queue),
            start: self.start,
            end: self.end,
        }
    }

    pub(in crate::buffer) fn chunks_from(self, offset: usize) -> Option<Iter<'a, T>> {
        self.get(offset..self.len()).map(Self::fragments)
    }

    /// Emits at most one view per original owner, retaining the same immutable
    /// queue whose segment capacity bounds the complete traversal to u32.
    pub(in crate::buffer::segments) fn views(
        &self,
        first: u32,
        logical: u32,
    ) -> impl Iterator<Item = storage::NonEmpty<buffer::View<'a, T>>> + '_
    where
        T: buffer::raw::Segment,
    {
        let logical = if self.is_empty() {
            self.end as usize
        } else {
            logical as usize
        };
        let mut entries = (&self.queue.owners).into_iter();
        if let Some(last) = first.checked_sub(1) {
            entries.nth(last as usize);
        }
        entries
            .scan(logical, move |logical, owner| {
                if *logical >= self.end as usize {
                    return None;
                }
                let start = (self.start as usize).saturating_sub(*logical);
                let end = self.end as usize - *logical;
                *logical += owner.len().get();
                Some(storage::NonEmpty::clamp(owner.as_inner(), start, end))
            })
            .flatten()
    }
}

const _: () = assert!(mem::size_of::<Slice<'static, u64>>() == 2 * mem::size_of::<u64>());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub offset: usize,
    pub amount: usize,
    pub floor: usize,
    pub ceiling: usize,
}

const _: () = assert!(size_of::<Bounds>() == 4 * size_of::<usize>());
