use std::{iter, marker, mem, ptr, slice};

use crate::{
    depot::{
        array::{self, copy, init},
        capacity,
    },
    mem::slot::Occupied,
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
        let entries = crate::mem::raw::cast_uninit::<U, T, N>(entries);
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

    pub(in crate::depot) fn at<'b, U, const N: usize>(
        guard: &init::Guard<'_, T, N, init::Vacant>,
        values: &'b [U; N],
    ) -> &'b U {
        // SAFETY: this phase was issued only after checking len < N.
        unsafe { values.get_unchecked(guard.as_slice().len()) }
    }

    pub(in crate::depot) fn paired<'b, 'c, U, const N: usize>(
        guard: &'b init::Guard<'_, T, N, init::Vacant>,
        values: &'c [U; N],
    ) -> iter::Zip<slice::Iter<'b, T>, slice::Iter<'c, U>> {
        let prefix = guard.as_slice();
        let len = array::Len::<N>(prefix.len() as u32);
        prefix.iter().zip(array::raw::prefix(len, values))
    }

    fn write(&mut self, at: usize, next: usize, value: T) {
        // SAFETY: each caller consumes a distinct vacancy before extending this prefix.
        unsafe { self.first.add(at).write(value) };
        self.len = next;
    }

    pub(in crate::depot) fn fill_vacancy<const N: usize>(
        slot: init::Guard<'a, T, N, init::Vacant>,
        value: T,
    ) -> Self {
        let mut storage = slot.into_iter();
        let at = storage.len;
        storage.write(at, at + 1, value);
        storage
    }

    pub(in crate::depot) fn fill_row<V, const N: usize>(
        row: init::Row<'_, 'a, '_, T, V, N>,
        value: T,
    ) {
        let storage = &mut row.guard.storage;
        let at = storage.len;
        storage.write(at, at + 1, value);
    }

    pub(in crate::depot) fn publish<'id, const N: usize>(
        slot: init::Slot<'_, 'a, 'id, T, N>,
        value: T,
    ) -> capacity::Key<'id, u8> {
        let init::Slot { prefix, slot } = slot;
        let at = slot.index();
        prefix.storage.write(at, slot.commit().get(), value);
        // SAFETY: the branded position is initialized and remains live until the scope ends.
        capacity::Key::new(unsafe { crate::depot::raw::Proof::new(at as u8) })
    }

    pub(in crate::depot) fn take_full<const N: usize>(
        full: init::Guard<'a, T, N, init::Full>,
    ) -> [T; N] {
        let storage = mem::ManuallyDrop::new(full.into_iter());
        // SAFETY: Full transfers all N elements; their former destructor is disarmed.
        unsafe { storage.first.cast::<[T; N]>().read() }
    }
}

impl<'a, T> Drain<'a, T> {
    pub(in crate::depot) fn key<'b, 'id, const N: usize>(
        prefix: &'b init::Prefix<'_, 'id, T, N>,
        key: capacity::Key<'id, u8>,
    ) -> &'b T {
        // SAFETY: only publish issues this invariant brand's keys; positions remain initialized.
        unsafe { prefix.as_slice().get_unchecked(*key.as_inner() as usize) }
    }

    pub(in crate::depot) fn key_mut<'b, 'id, const N: usize>(
        prefix: &'b mut init::Prefix<'_, 'id, T, N>,
        key: capacity::Key<'id, u8>,
    ) -> &'b mut T {
        // SAFETY: this exclusive projection retains the same branded position.
        unsafe {
            prefix
                .as_mut_slice()
                .get_unchecked_mut(*key.as_inner() as usize)
        }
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
        let mut source = owner.into_uninit();
        Self {
            first: ptr::NonNull::from_mut(source.get_mut()).cast(),
            len: N,
            borrow: marker::PhantomData,
        }
    }
}

impl<T> Drop for Drain<'_, T> {
    fn drop(&mut self) {
        // SAFETY: this terminal cursor owns exactly these unread values.
        unsafe {
            let entries = ptr::slice_from_raw_parts_mut(self.first.as_ptr(), self.len);
            ptr::drop_in_place(entries);
        }
    }
}

const _: () = assert!(size_of::<Drain<'static, u8>>() == 2 * size_of::<usize>());
