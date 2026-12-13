use std::{mem, ptr, slice::SliceIndex};

use crate::depot::{
    array::{self, Len, copy, init, sorted},
    capacity::Domain,
};

pub(super) mod drain;
pub(super) mod index;
pub(super) mod len;
pub(super) mod phase;
pub(super) mod radix;
pub(super) mod selected;
pub(super) mod sparse;
pub(super) mod staging;

struct Region<S, I>(S, I);

impl<'a, T, I: SliceIndex<[T]>> Region<&'a [T], I> {
    fn read(self) -> &'a I::Output {
        unsafe { self.0.get_unchecked(self.1) }
    }
}

impl<'a, T, I: SliceIndex<[T]>> Region<&'a mut [T], I> {
    fn write(self) -> &'a mut I::Output {
        unsafe { self.0.get_unchecked_mut(self.1) }
    }
}

pub(super) fn key<'b, 'id, T>(position: init::Position<&'b [T], Domain<'id>>) -> &'b T {
    Region(position.storage, position.at).read()
}

pub(super) fn key_mut<'b, 'id, T>(position: init::Position<&'b mut [T], Domain<'id>>) -> &'b mut T {
    Region(position.storage, position.at).write()
}

pub(super) fn insert_at<'a, T: Copy, const N: usize, const M: usize>(
    slot: &array::Vacancy<N>,
    values: &[T; M],
    value: T,
    out: &'a mut mem::MaybeUninit<[T; N]>,
) -> &'a mut [T; N] {
    array::Len::<M>::adjacent::<N>();
    let index = slot.index();
    // SAFETY: index <= M. Two disjoint copies and the gap value initialize all N positions.
    unsafe {
        let target = out.as_mut_ptr().cast::<T>();
        ptr::copy_nonoverlapping(values.as_ptr(), target, index);
        target.add(index).write(value);
        ptr::copy_nonoverlapping(values.as_ptr().add(index), target.add(index + 1), M - index);
        out.assume_init_mut()
    }
}

pub(super) const fn from_prefix<T, const N: usize, const M: usize>(
    values: [T; M],
) -> copy::Vec<T, N> {
    let len = Len::<N>::exact::<M>();
    let mut out = mem::MaybeUninit::<copy::Vec<T, N>>::uninit();
    let target = out.as_mut_ptr();
    // SAFETY: M fits N and MaybeUninit<T> has T's layout. Moving the array
    // initializes exactly the owned prefix. The remaining entries may be uninitialized.
    unsafe {
        (&raw mut (*target).entries).cast::<[T; M]>().write(values);
        (&raw mut (*target).len).write(len);
        out.assume_init()
    }
}

pub(super) fn ordered<T: Copy + Ord, const N: usize>(
    source: &mut copy::Vec<T, N>,
    value: T,
) -> Result<(), sorted::Error<T>> {
    let entries: &[T] = source;
    let position = match entries.binary_search(&value) {
        Ok(index) => {
            // SAFETY: the search found this index in the initialized prefix.
            let existing = *Region(entries, index).read();
            return Err(sorted::Error::Duplicate { value, existing });
        }
        Err(index) => index,
    };
    let slot = source
        .len
        .vacancy()
        .ok_or(sorted::Error::Full { value, capacity: N })?;
    // SAFETY: position is in 0..=len; the admitted vacancy fits the shifted suffix.
    unsafe {
        let start = source.entries.as_mut_ptr().add(position);
        ptr::copy(start, start.add(1), source.len.get() - position);
        start.write(mem::MaybeUninit::new(value));
    }
    source.len = slot.commit();
    Ok(())
}

pub(super) fn release<T, const N: usize>(cursor: &mut copy::IntoIter<T, N>) {
    let front = mem::replace(&mut cursor.front, cursor.back);
    // SAFETY: taking the remaining interval transfers its initialized values for destruction.
    let unread = Region(
        cursor.entries.as_mut_slice(),
        front.get()..cursor.back.get(),
    )
    .write();
    unsafe { unread.assume_init_drop() };
}
