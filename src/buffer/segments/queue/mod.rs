//! Exact-capacity retained segment queues.
use std::{mem, num::NonZero, ops};

use crate::{
    buffer::{hold, segments, storage::range},
    depot::capacity,
};

mod fifo;
mod sealed;

pub use fifo::Fifo;
pub use sealed::{
    drain::Drain,
    reads::{Array, Iter},
};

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
    segment: u32,
    start: u32,
}

/// Monotonic physical position tied to the queue it indexes.
impl<T> Cursor<'_, T> {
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

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub const fn len(&self) -> usize {
        self.queue.len()
    }
}

const _: () = assert!(mem::size_of::<Cursor<'static, u64>>() == 2 * mem::size_of::<u64>());

/// A validated logical byte range tied to its immutable queue owner.
pub struct Slice<'a, T> {
    queue: &'a Fifo<T>,
    start: u32,
    end: u32,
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
        range::Error::check(&range, self.len()).ok()?;
        Some(Self {
            queue: self.queue,
            start: self.start + range.start as u32,
            end: self.start + range.end as u32,
        })
    }

    #[must_use]
    pub const fn fragments(self) -> Iter<'a, T> {
        Iter::new(self.queue.cursor(), self.start, self.end)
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
