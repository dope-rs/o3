use std::{cell::UnsafeCell, marker::PhantomData, num::NonZero};

use crate::{
    buffer::{
        self,
        segments::{self, scatter::Take},
    },
    depot::arena::linked,
};

mod anchor;
mod sealed;

pub(super) use anchor::Anchor;

pub(super) fn next<'data, C: buffer::raw::Scatter<'data>, const MAX: usize>(
    take: &mut Take<'_, 'data, C, MAX>,
) -> Option<buffer::raw::Chunk<'data, MAX>> {
    const { assert!(MAX > 0) };
    let cap = NonZero::new(take.remaining.min(MAX))?;
    let chunk = C::advance(Step {
        cursor: take.cursor,
        cap,
        data: PhantomData,
    });
    take.remaining -= chunk.len().get();
    Some(chunk)
}

/// A movable traversal checkpoint containing no borrowed addresses.
/// Prefix removal requires rebasing before the same source is resumed.
#[derive(Clone, Copy, Debug)]
pub struct Position {
    pub(in crate::buffer) index: linked::raw::Index,
    pub(in crate::buffer) range: u32,
    pub(in crate::buffer) start: usize,
}

impl Position {
    pub const fn new() -> Self {
        Self {
            index: linked::raw::Index::NONE,
            range: u32::MAX,
            start: 0,
        }
    }

    pub fn rebase(&mut self, removed: NonZero<usize>) {
        match self.start.checked_sub(removed.get()) {
            Some(start) => self.start = start,
            None => *self = Self::new(),
        }
    }
}

impl Default for Position {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = assert!(size_of::<Position>() == 2 * size_of::<usize>());

/// A retained owner and its private traversal checkpoint.
pub struct Retained<'d, I: Copy = (), R: Copy = ()> {
    data: segments::raw::Data<'d, I, R>,
    position: UnsafeCell<Position>,
}

impl<'d, I: Copy, R: Copy> From<segments::raw::Data<'d, I, R>> for Retained<'d, I, R> {
    fn from(data: segments::raw::Data<'d, I, R>) -> Self {
        Self {
            data,
            position: UnsafeCell::new(Position::new()),
        }
    }
}

impl<'d, I: Copy, R: Copy> Retained<'d, I, R> {
    /// Returns a nonempty suffix, preserving the checkpoint on a miss.
    pub fn cursor(&self, offset: usize) -> Option<segments::raw::Cursor<'_, 'd, R>> {
        // SAFETY: only this unchanged owner can establish or advance its checkpoint.
        unsafe { segments::raw::Cursor::select(&self.data, &mut *self.position.get(), offset) }.ok()
    }

    pub const fn data(&self) -> &segments::raw::Data<'d, I, R> {
        &self.data
    }

    pub fn into_inner(self) -> segments::raw::Data<'d, I, R> {
        self.data
    }
}

pub struct Step<'cursor, 'data, C: ?Sized, const MAX: usize> {
    cursor: &'cursor mut C,
    cap: NonZero<usize>,
    data: PhantomData<*mut &'data ()>,
}

impl<'cursor, 'data, C: buffer::raw::Scatter<'data> + ?Sized, const MAX: usize>
    Step<'cursor, 'data, C, MAX>
{
    /// # Safety
    /// `cap` must fit both `MAX` and `cursor.remaining()` for this loan.
    pub unsafe fn new(cursor: &'cursor mut C, cap: NonZero<usize>) -> Self {
        Self {
            cursor,
            cap,
            data: PhantomData,
        }
    }

    pub fn into_parts(self) -> (&'cursor mut C, NonZero<usize>) {
        (self.cursor, self.cap)
    }
}
