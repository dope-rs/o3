use std::{mem, mem::MaybeUninit, num::NonZero};

use crate::{
    buffer::{
        self,
        segments::{
            queue::{Bounds, Cursor},
            scatter,
        },
        storage,
    },
    depot::queue::ring,
};

type Fragment<'a, T> = storage::NonEmpty<buffer::View<'a, T>>;

struct At<'s, S, P>(&'s mut S, P);

impl<'a, T: buffer::raw::Retained> At<'_, Cursor<'a, T>, u32> {
    fn locate(self) -> buffer::View<'a, T> {
        let At(cursor, offset) = self;
        loop {
            // SAFETY: each initialized owner is nonempty and their lengths sum
            // to the queue length, so a containing owner exists after the floor.
            let owner = unsafe { ring::raw::get(&cursor.queue.owners, cursor.segment as usize) };
            let view = buffer::View::new(owner.as_inner());
            let end = cursor.start + view.len() as u32;
            if offset < end {
                return view;
            }
            cursor.segment += 1;
            cursor.start = end;
        }
    }
}

/// An exact array-sized range retaining its immutable queue owner.
pub struct Array<'a, T, const N: usize> {
    source: Iter<'a, T>,
}

impl<'a, T: buffer::raw::Retained, const N: usize> Array<'a, T, N> {
    pub fn try_new(location: &Cursor<'a, T>, offset: usize) -> Result<Self, Bounds> {
        let end = location.end(offset, N)?;
        Ok(Self {
            source: Iter::new(Cursor { ..*location }, offset as u32, end),
        })
    }

    /// Borrows a contiguous array or initializes the scratch array across fragments.
    pub fn read<'out>(mut self, target: &'out mut MaybeUninit<[u8; N]>) -> &'out [u8; N]
    where
        'a: 'out,
    {
        At(&mut self.source, target).read()
    }

    pub fn copy(self, target: &mut [u8; N]) {
        // SAFETY: admission proves the immutable range has exactly N disjoint bytes.
        unsafe { buffer::raw::IteratorExt::copy_to(self.source, target.as_mut_ptr()) };
    }
}

const _: () = assert!(size_of::<Array<'static, (), 9>>() == 3 * size_of::<usize>());

impl<'out, 'a: 'out, T: buffer::raw::Retained, const N: usize>
    At<'_, Iter<'a, T>, &'out mut MaybeUninit<[u8; N]>>
{
    fn read(self) -> &'out [u8; N] {
        let At(source, target) = self;
        let Some(cap) = NonZero::new(N) else {
            return &[0; N];
        };
        let first = At(source, cap).take().into_storage().as_slice();
        if let Some(bytes) = first.first_chunk() {
            return bytes;
        }
        let end = source.end;
        source.end = source.start + (N - first.len()) as u32;
        let ptr = target.as_mut_ptr().cast::<u8>();
        // SAFETY: first and the bounded suffix partition exactly N initialized
        // bytes, disjoint from the exclusive target.
        unsafe {
            buffer::raw::Transfer::copy_to(first, ptr);
            buffer::raw::IteratorExt::copy_to(&mut *source, ptr.add(first.len()));
            source.end = end;
            target.assume_init_ref()
        }
    }
}

/// Allocation-free iterator over the physical fragments of one queue slice.
pub struct Iter<'a, T> {
    location: Cursor<'a, T>,
    start: u32,
    end: u32,
}

impl<'a, T> Iter<'a, T> {
    pub(in crate::buffer::segments::queue) const fn new(
        location: Cursor<'a, T>,
        start: u32,
        end: u32,
    ) -> Self {
        Self {
            location,
            start,
            end,
        }
    }

    pub(in crate::buffer) fn remaining(&self) -> usize {
        (self.end - self.start) as usize
    }

    pub(super) fn start_at(mut self, offset: usize) -> Option<Self> {
        if offset > self.remaining() {
            return None;
        }
        self.start += offset as u32;
        Some(self)
    }
}

impl<'a, T: buffer::raw::Retained> Iterator for Iter<'a, T> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        Some(self.next_view()?.into_storage().as_slice())
    }
}

const _: () = assert!(mem::size_of::<Iter<'static, u64>>() == 3 * mem::size_of::<u64>());

impl<'a, T: buffer::raw::Retained> At<'_, Iter<'a, T>, NonZero<usize>> {
    fn take(self) -> Fragment<'a, T> {
        let At(parts, cap) = self;
        let mut view = At(&mut parts.location, parts.start).locate();
        let local = (parts.start - parts.location.start) as usize;
        let span = view.len() - local;
        let len = span.min(cap.get());
        let selected = unsafe { buffer::raw::Input::from_parts(&mut view, local..local + len) };
        buffer::raw::Store::restrict(selected);
        parts.start += len as u32;
        if len == span {
            parts.location.segment += 1;
            parts.location.start = parts.start;
        }
        // SAFETY: a positive cap and the nonempty owner suffix yield a positive view.
        unsafe { buffer::raw::Source::nonempty(view) }
    }
}

impl<'a, T: buffer::raw::Retained> Iter<'a, T> {
    pub(in crate::buffer) fn take_view<const MAX: usize>(
        step: scatter::raw::Step<'_, 'a, Self, MAX>,
    ) -> Fragment<'a, T> {
        let (parts, cap) = step.into_parts();
        At(parts, cap).take()
    }

    /// Borrows or assembles the next array, advancing only on success.
    pub fn try_read<'out, const N: usize>(
        &mut self,
        target: &'out mut MaybeUninit<[u8; N]>,
    ) -> Result<&'out [u8; N], Bounds>
    where
        'a: 'out,
    {
        if N > self.remaining() {
            return Err(Bounds {
                offset: self.start as usize,
                amount: N,
                floor: self.location.start as usize,
                ceiling: self.end as usize,
            });
        }
        Ok(At(self, target).read())
    }

    pub(in crate::buffer::segments) fn front(
        &mut self,
    ) -> Option<(Fragment<'a, T>, NonZero<u32>, NonZero<usize>)> {
        let len = NonZero::new(self.remaining())?;
        let first = At(self, len).take();
        if self.start == self.end {
            return Some((first, NonZero::<u32>::MIN, len));
        }
        let past = if self.end as usize == self.location.queue.len() {
            self.location.queue.segments() as u32
        } else {
            let mut last = Cursor { ..self.location };
            let _ = At(&mut last, self.end - 1).locate();
            last.segment + 1
        };
        // SAFETY: including the first owner gives a positive count within the ring length.
        let count = unsafe { NonZero::new_unchecked(past - self.location.segment + 1) };
        Some((first, count, len))
    }

    pub(in crate::buffer::segments) fn next_view(&mut self) -> Option<Fragment<'a, T>> {
        let cap = NonZero::new(self.remaining())?;
        Some(At(self, cap).take())
    }
}
