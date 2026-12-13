use std::{io, mem::MaybeUninit, ops::ControlFlow};

use crate::buffer::segments::scatter::sealed::{Bound, MAX};
use crate::{
    base::marker::ThreadBound,
    buffer::{self, bytes::bounded::Value, segments::scatter},
    depot::array,
    mem::sealed::cast_uninit,
};

const ZERO: Bound = Bound::exact::<0>();

const _: () = {
    assert!(size_of::<io::IoSlice<'_>>() == size_of::<[usize; 2]>());
    assert!(align_of::<io::IoSlice<'_>>() == align_of::<[usize; 2]>());
};

/// Reusable descriptor places, never initialized at the storage lifetime.
pub struct Storage<const N: usize> {
    slots: [MaybeUninit<[usize; 2]>; N],
    _thread: ThreadBound,
}

impl<const N: usize> Default for Storage<N> {
    fn default() -> Self {
        Self {
            slots: [MaybeUninit::uninit(); N],
            _thread: ThreadBound::NEW,
        }
    }
}

impl<const N: usize> Storage<N> {
    pub fn prefix(&mut self, limit: Bound) -> Prefix<'_, N> {
        Prefix {
            slots: cast_uninit(&mut self.slots),
            count: array::Len::ZERO,
            initial: limit,
            left: limit,
            _thread: ThreadBound::NEW,
        }
    }
}

/// Exclusive descriptor storage and the unspent part of one transfer.
pub struct Prefix<'a, const N: usize> {
    slots: &'a mut [MaybeUninit<io::IoSlice<'a>>; N],
    count: array::Len<N>,
    initial: Bound,
    left: Bound,
    _thread: ThreadBound,
}

impl<'a, const N: usize> Prefix<'a, N> {
    pub const fn left(&self) -> Bound {
        self.left
    }

    pub fn append<'d: 'a, C: buffer::raw::Scatter<'d>>(
        &mut self,
        cursor: &mut C,
    ) -> ControlFlow<()> {
        let _ = self.body(cursor, false);
        if self.left == ZERO || self.count == array::Len::MAX {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }

    /// Returns a direct span only when it covers both the entire body and transfer.
    pub fn body<'d: 'a, C: buffer::raw::Scatter<'d>>(
        &mut self,
        cursor: &mut C,
        direct: bool,
    ) -> Option<buffer::raw::Chunk<'a, MAX>> {
        let mut slot = self.count.vacancy()?;
        let left = self.left.into_usize();
        if left == 0 {
            return None;
        }
        let mut input = scatter::Take::<_, MAX>::new(cursor, usize::MAX);
        let direct = direct && self.count.is_empty() && input.len() == left;
        let admitted = left.min(input.len());
        input.remaining = admitted;
        let mut part = input.next();
        if direct && input.is_empty() {
            self.initial = ZERO;
            self.left = ZERO;
            return part;
        }
        while let Some(chunk) = part {
            slot.get_mut(self.slots)
                .write(io::IoSlice::new(chunk.bytes()));
            self.count = slot.commit();
            let Some(next) = self.count.vacancy() else {
                break;
            };
            slot = next;
            part = input.next();
        }
        // SAFETY: Take debited exactly its emitted spans, at most the admitted budget.
        self.left = unsafe { Bound::from_proven((left - (admitted - input.len())) as u32) };
        None
    }

    pub fn finish(self) -> Vectors<'a, N> {
        // SAFETY: every committed slot holds one positive extent borrowed through 'a.
        let slices = unsafe { self.count.prefix(self.slots).assume_init_ref() };
        Vectors {
            slices,
            bytes: self.initial.abs_diff(self.left),
            _thread: ThreadBound::NEW,
        }
    }
}

/// One immutable prefix and its exact initialized byte count.
pub struct Vectors<'a, const N: usize> {
    slices: &'a [io::IoSlice<'a>],
    bytes: Bound,
    _thread: ThreadBound,
}

impl<'a, const N: usize> Vectors<'a, N> {
    pub const fn bytes(&self) -> Bound {
        self.bytes
    }

    pub const fn as_slices(&self) -> &'a [io::IoSlice<'a>] {
        self.slices
    }

    pub fn contiguous(&self) -> Option<buffer::raw::Chunk<'a, MAX>> {
        let [extent] = self.slices else {
            return None;
        };
        // SAFETY: the sole positive extent covers the entire bounded transfer.
        Some(unsafe { buffer::raw::Chunk::new(extent) })
    }
}

impl<'a, const N: usize> buffer::raw::Chunks for Vectors<'a, N> {
    type Cursor<'d>
        = VectorCursor<'a, N>
    where
        Self: 'd;

    fn len(&self) -> usize {
        self.bytes.into_usize()
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        VectorCursor {
            slices: self.slices,
            local: 0,
            remaining: self.bytes,
            _thread: ThreadBound::NEW,
        }
    }
}

/// An independent traversal of the original descriptor and backing loans.
#[derive(Clone, Copy)]
pub struct VectorCursor<'a, const N: usize> {
    slices: &'a [io::IoSlice<'a>],
    local: u32,
    remaining: Bound,
    _thread: ThreadBound,
}

impl<const N: usize> VectorCursor<'_, N> {
    /// # Safety
    /// The caller has admitted bytes within this exact remaining suffix.
    unsafe fn consume(&mut self, bytes: usize) {
        let left = self.remaining.get() - bytes as u32;
        // SAFETY: subtraction only shortens the bounded remainder.
        self.remaining = unsafe { Bound::from_proven(left) };
        if left == 0 {
            self.slices = &[];
            self.local = 0;
            return;
        }
        let mut offset = self.local as usize + bytes;
        while offset != 0 {
            // SAFETY: the positive suffix begins in an initialized descriptor.
            let (head, rest) = unsafe { self.slices.split_at_unchecked(1) };
            let len = head[0].len();
            if offset < len {
                break;
            }
            offset -= len;
            self.slices = rest;
        }
        self.local = offset as u32;
    }
}

impl<'a, const N: usize> Stream<'a> for VectorCursor<'a, N> {
    fn write_to(&mut self, limit: Bound, writer: &mut impl io::Write) -> io::Result<usize> {
        let offered = self.remaining.min(limit).into_usize();
        if offered == 0 {
            let _ = writer.write_vectored(&[])?;
            return Ok(0);
        }
        let mut end = *self;
        // SAFETY: offered is capped by this suffix.
        unsafe { end.consume(offered) };
        let count = self.slices.len() - end.slices.len() + usize::from(end.local != 0);
        // SAFETY: the positive offer reaches exactly these initialized descriptors.
        let slices = unsafe { self.slices.get_unchecked(..count) };
        let written = if self.local == 0 && end.local == 0 {
            writer.write_vectored(slices)?
        } else {
            let mut scratch = [MaybeUninit::uninit(); N];
            // SAFETY: 1..=N descriptors, clipped inside their original endpoints.
            // Every output slot is initialized exactly once before the call.
            unsafe {
                let last = count - 1;
                let out = scratch.get_unchecked_mut(..count);
                let mut tail: &[u8] = slices.get_unchecked(last);
                if end.local != 0 {
                    tail = tail.get_unchecked(..end.local as usize);
                }
                if last == 0 {
                    tail = tail.get_unchecked(self.local as usize..);
                } else {
                    let head = slices.get_unchecked(0).get_unchecked(self.local as usize..);
                    out.get_unchecked_mut(0).write(io::IoSlice::new(head));
                    out.get_unchecked_mut(1..last)
                        .write_copy_of_slice(slices.get_unchecked(1..last));
                }
                out.get_unchecked_mut(last).write(io::IoSlice::new(tail));
                writer.write_vectored(out.assume_init_ref())?
            }
        };
        if written >= offered {
            *self = end;
            return Ok(offered);
        }
        if written != 0 {
            // SAFETY: short acceptance is strictly within the offered bound.
            unsafe { self.consume(written) };
        }
        Ok(written)
    }
}

// SAFETY: the descriptor borrow retains each immutable extent through 'a.
// The local offset stays strictly inside the head until its final byte is emitted.
unsafe impl<'a: 'd, 'd, const N: usize> buffer::raw::Scatter<'d> for VectorCursor<'a, N> {
    fn remaining(&self) -> usize {
        self.remaining.into_usize()
    }

    fn seek(mut self, offset: usize) -> Option<Self> {
        if offset > self.remaining.into_usize() {
            return None;
        }
        // SAFETY: offset is in this exact suffix, including exhaustion.
        unsafe { self.consume(offset) };
        Some(self)
    }

    fn advance<const CAP: usize>(
        step: scatter::raw::Step<'_, 'd, Self, CAP>,
    ) -> buffer::raw::Chunk<'d, CAP> {
        let (cursor, cap) = step.into_parts();
        // SAFETY: the positive grant proves an initialized head and a local suffix.
        let (head, rest) = unsafe { cursor.slices.split_at_unchecked(1) };
        let bytes = unsafe { head[0].get_unchecked(cursor.local as usize..) };
        let len = bytes.len().min(cap.get());
        if len == bytes.len() {
            cursor.slices = rest;
            cursor.local = 0;
        } else {
            cursor.local += len as u32;
        }
        // SAFETY: the emitted positive prefix fits the grant and the retained suffix.
        unsafe {
            cursor.remaining = Bound::from_proven(cursor.remaining.get() - len as u32);
            buffer::raw::Chunk::new(bytes.get_unchecked(..len))
        }
    }
}

pub struct Progress<C> {
    cursor: C,
    total: Bound,
}

impl<'a> From<Value<&'a [u8]>> for Progress<&'a [u8]> {
    fn from(value: Value<&'a [u8]>) -> Self {
        Self {
            cursor: value.as_slice(),
            total: value.len(),
        }
    }
}

impl<'a, const N: usize> From<VectorCursor<'a, N>> for Progress<VectorCursor<'a, N>> {
    fn from(cursor: VectorCursor<'a, N>) -> Self {
        Self {
            total: cursor.remaining,
            cursor,
        }
    }
}

pub trait Stream<'a>: buffer::raw::Scatter<'a> + Copy {
    fn write_to(&mut self, limit: Bound, writer: &mut impl io::Write) -> io::Result<usize>;
}

impl<'a, C: Stream<'a>> Progress<C> {
    pub fn remaining(&self) -> usize {
        self.cursor.remaining()
    }

    pub fn consumed(&self) -> Bound {
        unsafe { Bound::from_proven(self.total.get() - self.remaining() as u32) }
    }

    pub fn take(&mut self, limit: usize) -> scatter::Take<'_, 'a, C> {
        scatter::Take::new(&mut self.cursor, limit)
    }

    pub fn write(&mut self, limit: Bound, writer: &mut impl io::Write) -> io::Result<usize> {
        self.cursor.write_to(limit, writer)
    }
}

impl<'a> Stream<'a> for &'a [u8] {
    fn write_to(&mut self, limit: Bound, writer: &mut impl io::Write) -> io::Result<usize> {
        let offer = limit.into_usize().min(self.len());
        let written = writer.write(&self[..offer])?.min(offer);
        *self = &self[written..];
        Ok(written)
    }
}
