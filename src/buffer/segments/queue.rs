//! Exact-capacity retained segment queues.
use crate::{
    alloc, buffer,
    buffer::{
        hold, is_within, segments, storage, storage::NonEmpty, write::consume,
        write::consume::Consume,
    },
    depot::{self, capacity, queue::ring},
    mem::Rejected,
};
use std::{mem, num::NonZero, ops};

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
                location: Cursor {
                    queue: location.queue,
                    segment: location.segment,
                    start: location.start,
                },
                start: offset as u32,
                end,
            },
        })
    }

    pub fn contiguous(&mut self) -> Option<&'a [u8; N]> {
        let Some(cap) = NonZero::new(N) else {
            return Some(&[0; N]);
        };
        // SAFETY: array admission retains exactly N bytes without advancing this cursor.
        unsafe { self.source.peek_chunk::<{ usize::MAX }>(cap) }
            .bytes()
            .as_array()
    }

    /// Copies into the array whose size was proved at construction.
    pub fn copy(self, target: &mut [u8; N]) {
        // SAFETY: admission retains exactly N immutable source bytes,
        // disjoint from this exclusive destination of the same length.
        unsafe { buffer::raw::IteratorExt::copy_to(self.source, target.as_mut_ptr()) };
    }
}

const _: () = assert!(size_of::<Array<'static, (), 9>>() == 3 * size_of::<usize>());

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

/// Allocation-free iterator over the physical fragments of one queue slice.
pub struct Iter<'a, T> {
    location: Cursor<'a, T>,
    start: u32,
    end: u32,
}

impl<'a, T> Iter<'a, T> {
    pub(in crate::buffer::segments::queue) const fn new(slice: Slice<'a, T>) -> Self {
        Self {
            location: Cursor::new(slice.queue),
            start: slice.start,
            end: slice.end,
        }
    }
}

impl<'a, T: buffer::raw::Segment> Iter<'a, T> {
    pub(in crate::buffer) fn remaining(&self) -> usize {
        (self.end - self.start) as usize
    }

    /// # Safety
    /// The caller proves cap <= self.remaining() and cap <= MAX.
    unsafe fn peek_chunk<const MAX: usize>(
        &mut self,
        cap: NonZero<usize>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        // SAFETY: positive remaining bytes lie in this cursor's admitted queue range.
        let (location, bytes) = unsafe { self.location.locate(self.start) };
        let start = (self.start - location.start) as usize;
        let len = (bytes.len().get() - start).min(cap.get());
        // SAFETY: start lies inside this item and cap bounds the positive suffix.
        let part = unsafe { bytes.bytes().get_unchecked(start..start + len) };
        self.location = location;
        // SAFETY: len is positive, <= cap <= MAX, and retains the queue borrow.
        unsafe { buffer::raw::Chunk::new(part) }
    }

    /// # Safety
    /// The caller proves cap <= self.remaining() and cap <= MAX.
    pub(in crate::buffer) unsafe fn next_chunk<const MAX: usize>(
        &mut self,
        cap: NonZero<usize>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        // SAFETY: the caller supplies this unchanged cursor's exact cap bounds.
        let chunk = unsafe { self.peek_chunk(cap) };
        self.start += chunk.len().get() as u32;
        chunk
    }
}

impl<'a, T: buffer::raw::Segment> Iterator for Iter<'a, T> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        let left = NonZero::new(buffer::raw::Scatter::remaining(self))?;
        // SAFETY: left is this cursor's positive remaining range and fits usize::MAX.
        Some(unsafe { self.next_chunk::<{ usize::MAX }>(left) }.bytes())
    }
}

const _: () = assert!(mem::size_of::<Iter<'static, u64>>() == 3 * mem::size_of::<u64>());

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

/// One exact ring owning its initialized segments and their byte total.
pub struct Fifo<T> {
    pub(in crate::buffer::segments) owners: ring::Fifo<NonEmpty<T>>,
    pub(in crate::buffer::segments) len: u32,
    byte_capacity: u32,
}

impl<T> Fifo<T> {
    /// Allocates the complete owner ring. Successful construction makes every
    /// queue operation allocation-free.
    pub fn try_with(capacity: Capacity) -> Result<Self, alloc::Error> {
        Ok(Self {
            owners: ring::Fifo::try_new(capacity.segments())?,
            len: 0,
            byte_capacity: capacity.bytes().raw(),
        })
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    #[must_use]
    pub const fn spare_len(&self) -> usize {
        (self.byte_capacity - self.len) as usize
    }

    #[must_use]
    pub fn segments(&self) -> usize {
        self.owners.len()
    }

    /// Borrows the largest prefix within `max` from this unchanged queue.
    #[must_use]
    pub fn prefix(&self, max: usize) -> Slice<'_, T> {
        let mut prefix = Slice::all(self);
        prefix.end = self.len().min(max) as u32;
        prefix
    }

    #[must_use]
    pub fn cursor(&self) -> Cursor<'_, T> {
        Cursor::new(self)
    }

    pub(in crate::buffer) const fn fragments(&self) -> Iter<'_, T> {
        Iter::new(Slice::all(self))
    }

    pub(in crate::buffer::segments::queue) fn as_slices(&self) -> (&[NonEmpty<T>], &[NonEmpty<T>]) {
        self.owners.as_slices()
    }

    pub(in crate::buffer::segments::queue) fn entries(&self) -> impl Iterator<Item = &NonEmpty<T>> {
        (&self.owners).into_iter()
    }
}

impl<T: buffer::raw::Segment> Fifo<T> {
    /// Appends without copying. Empty segments are discarded and every failed
    /// admission returns the original owner unchanged.
    pub fn try_push(&mut self, seg: T) -> Result<(), Rejected<T, Error>> {
        let Ok(seg) = NonEmpty::try_new(seg) else {
            return Ok(());
        };
        let size = seg.len();
        if size.get() > self.spare_len() {
            return Err(Rejected::new(
                seg.into_storage(),
                Error::Bytes {
                    requested: size,
                    available: self.spare_len(),
                },
            ));
        }
        let capacity = self.owners.capacity();
        let Some(vacant) = self.owners.vacant() else {
            return Err(Rejected::new(
                seg.into_storage(),
                Error::Segments { capacity },
            ));
        };
        let len = self.len + size.get() as u32;
        vacant.push_back(seg);
        self.len = len;
        Ok(())
    }
}

impl<T: buffer::raw::Segment> Consume for Fifo<T> {
    fn remaining(&self) -> usize {
        self.len as usize
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        Drain::try_new(self, amount)?.commit();
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let amount = max.min(self.len as usize);
        Drain {
            target: self,
            amount,
        }
        .commit();
        amount
    }
}

/// A validated prefix retaining its exclusive owner through inspection and commit.
#[must_use]
pub struct Drain<'a, T> {
    pub(in crate::buffer::segments) target: &'a mut T,
    pub(in crate::buffer::segments) amount: usize,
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
            let len = front.get().len();
            if let Some(tail) = front.get_mut().tail(amount.get()) {
                tail.commit();
                return;
            }
            left = NonZero::new(amount.get() - len.get());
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

pub struct Cursor<'a, T> {
    pub(in crate::buffer::segments::queue) queue: &'a Fifo<T>,
    pub(in crate::buffer::segments) segment: u32,
    pub(in crate::buffer::segments) start: u32,
}

impl<'a, T> Cursor<'a, T> {
    pub(in crate::buffer::segments::queue) const fn new(queue: &'a Fifo<T>) -> Self {
        Self {
            queue,
            segment: 0,
            start: 0,
        }
    }

    pub(in crate::buffer::segments::queue) fn end(
        &self,
        offset: usize,
        len: usize,
    ) -> Result<u32, Bounds> {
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
        self.end(offset, 0)?;
        // SAFETY: admission retains this cursor and its inclusive queue bounds.
        *self = unsafe { self.at(offset as u32) };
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
        // SAFETY: the admitted offset is below the end handled above.
        unsafe { self.locate(offset) }.0
    }

    /// # Safety
    /// `offset` is at least this cursor's start and below this queue's byte length.
    pub(in crate::buffer::segments::queue) unsafe fn locate(
        &self,
        offset: u32,
    ) -> (Self, buffer::raw::Chunk<'a>) {
        let (first, second) = self.queue.as_slices();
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
                return (
                    Self {
                        queue: self.queue,
                        segment,
                        start,
                    },
                    bytes,
                );
            }
            segment += 1;
            start = end;
        }
    }
}

const _: () = assert!(mem::size_of::<Cursor<'static, u64>>() == 2 * mem::size_of::<u64>());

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
    pub(in crate::buffer::segments::queue) const fn all(queue: &'a Fifo<T>) -> Self {
        Self {
            queue,
            start: 0,
            end: queue.len,
        }
    }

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
        let bytes = self.fragments().next()?;
        (bytes.len() == self.len()).then_some(bytes)
    }

    #[must_use]
    pub const fn fragments(self) -> Iter<'a, T> {
        Iter::new(self)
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
        let mut entries = self.queue.entries();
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
