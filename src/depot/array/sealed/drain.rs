use std::{iter, marker, mem, ptr, slice};

use crate::{
    alloc::array,
    depot::array::{copy, init},
    mem::{
        sealed,
        slot::{Occupied, Vacant},
    },
};

/// Exclusive ownership of initialized elements in caller-provided array storage.
#[derive(Debug)]
#[must_use = "dropping the iterator releases its unread values"]
pub struct Drain<'a, T> {
    first: ptr::NonNull<T>,
    len: usize,
    borrow: marker::PhantomData<&'a mut [mem::MaybeUninit<T>]>,
}

impl<'a, T> Drain<'a, T> {
    pub(in crate::depot) fn empty<U, const N: usize>(
        entries: &'a mut [mem::MaybeUninit<U>; N],
    ) -> Self {
        let entries = sealed::cast_uninit::<U, T, N>(entries);
        Self {
            first: ptr::NonNull::from_mut(entries).cast(),
            len: 0,
            borrow: marker::PhantomData,
        }
    }

    pub(in crate::depot) const fn extent(&self) -> usize {
        self.len
    }

    pub fn as_slice(&self) -> &[T] {
        // SAFETY: the cursor owns exactly len initialized elements starting at first.
        unsafe { slice::from_raw_parts(self.first.as_ptr(), self.len) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [T] {
        // SAFETY: the same initialized range is exclusively borrowed.
        unsafe { slice::from_raw_parts_mut(self.first.as_ptr(), self.len) }
    }

    pub(in crate::depot) fn publish<B>(position: init::Position<&mut Self, B>, value: T) -> usize {
        let init::Position { storage, at, .. } = position;
        // SAFETY: each caller consumes a distinct vacancy before extending this prefix.
        unsafe { storage.first.add(at).write(value) };
        storage.len = at + 1;
        at
    }

    pub(in crate::depot) fn take<const N: usize>(source: &'a mut copy::Vec<T, N>) -> Self {
        let entries = source.take_entries();
        let len = entries.len();
        Self {
            first: ptr::NonNull::from_mut(entries).cast(),
            len,
            borrow: marker::PhantomData,
        }
    }
}

impl<T> Iterator for Drain<'_, T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let first = self.first;
        self.len -= 1;
        // SAFETY: retiring the live first position leaves len elements from its successor.
        unsafe {
            self.first = first.add(1);
            Some(first.read())
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len, Some(self.len))
    }
}

impl<T> ExactSizeIterator for Drain<'_, T> {}
impl<T> iter::FusedIterator for Drain<'_, T> {}

impl<'a, T, const N: usize> From<Occupied<'a, [T; N]>> for Drain<'a, T> {
    fn from(owner: Occupied<'a, [T; N]>) -> Self {
        Self::new(owner.into_uninit(), N)
    }
}

impl<'a, T, const N: usize, P> From<array::raw::Fill<Vacant<'a, [T; N]>, P>> for Drain<'a, T> {
    fn from(fill: array::raw::Fill<Vacant<'a, [T; N]>, P>) -> Self {
        let (source, len) = fill.into_parts();
        Self::new(source, len)
    }
}

impl<'a, T> Drain<'a, T> {
    fn new<const N: usize>(mut source: Vacant<'a, [T; N]>, len: usize) -> Self {
        Self {
            first: ptr::NonNull::from_mut(source.get_mut()).cast(),
            len,
            borrow: marker::PhantomData,
        }
    }
}

impl<T> Drop for Drain<'_, T> {
    fn drop(&mut self) {
        // SAFETY: this terminal cursor owns exactly these unread values.
        unsafe { ptr::drop_in_place(self.as_mut_slice()) };
    }
}

const _: () = assert!(size_of::<Drain<'static, u8>>() == 2 * size_of::<usize>());
