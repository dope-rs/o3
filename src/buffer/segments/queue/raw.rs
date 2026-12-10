use std::{mem::MaybeUninit, num::NonZero};

use crate::{
    buffer::{
        self,
        segments::queue::{Array, Bounds, Cursor, Drain, Iter},
        storage,
    },
    depot::queue::ring,
};

pub(super) fn commit<T: buffer::raw::Segment>(drain: Drain<'_, T>) {
    let queue = drain.target;
    queue.len -= drain.amount;
    let mut left = NonZero::new(drain.amount as usize);
    while let Some(amount) = left {
        // SAFETY: Drain retains the admitted byte prefix and exclusive
        // owner. Positive remaining bytes prove this initialized front.
        let mut front = unsafe { ring::raw::Front::new(&mut queue.owners) };
        let owner = front.get_mut();
        if let Some(tail) = owner.tail(amount.get()) {
            tail.commit();
            return;
        }
        left = NonZero::new(amount.get() - owner.len().get());
        front.discard();
    }
}

/// # Safety
/// `offset` is at least the cursor's floor and below the retained queue's byte length.
unsafe fn locate<'a, T: buffer::raw::Segment>(
    cursor: &mut Cursor<'a, T>,
    offset: u32,
) -> buffer::View<'a, T> {
    loop {
        // SAFETY: each initialized owner is nonempty and their lengths sum
        // to the queue length, so a containing owner exists after the floor.
        let owner = unsafe { ring::raw::get(&cursor.queue.owners, cursor.segment as usize) };
        let mut view = buffer::View::new(owner.as_inner());
        let end = cursor.start + view.len() as u32;
        if offset < end {
            // SAFETY: this offset is inside the same retained owner's extent.
            view.proof = unsafe { view.proof.get_unchecked((offset - cursor.start) as usize..) };
            return view;
        }
        cursor.segment += 1;
        cursor.start = end;
    }
}

pub(super) fn read<'a: 'out, 'out, T: buffer::raw::Segment, const N: usize>(
    mut array: Array<'a, T, N>,
    target: &'out mut MaybeUninit<[u8; N]>,
) -> &'out [u8; N] {
    // SAFETY: constructing the array admitted exactly N bytes.
    unsafe { read_exact(&mut array.source, target) }
}

pub(super) fn try_read<'a: 'out, 'out, T: buffer::raw::Segment, const N: usize>(
    source: &mut Iter<'a, T>,
    target: &'out mut MaybeUninit<[u8; N]>,
) -> Result<&'out [u8; N], Bounds> {
    if N > source.remaining() {
        return Err(Bounds {
            offset: source.start as usize,
            amount: N,
            floor: source.location.start as usize,
            ceiling: source.end as usize,
        });
    }
    // SAFETY: the exclusive cursor retains the admitted N-byte prefix.
    Ok(unsafe { read_exact(source, target) })
}

/// # Safety
/// The cursor has at least N bytes remaining.
unsafe fn read_exact<'a: 'out, 'out, T: buffer::raw::Segment, const N: usize>(
    source: &mut Iter<'a, T>,
    target: &'out mut MaybeUninit<[u8; N]>,
) -> &'out [u8; N] {
    let Some(cap) = NonZero::new(N) else {
        return &[0; N];
    };
    // SAFETY: the N-byte prefix was admitted.
    let first = unsafe { take_view(source, cap) }.into_storage().as_slice();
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

pub(super) fn copy<T: buffer::raw::Segment, const N: usize>(
    array: Array<'_, T, N>,
    target: &mut [u8; N],
) {
    // SAFETY: admission proves the immutable range has exactly N disjoint bytes.
    unsafe { buffer::raw::IteratorExt::copy_to(array.source, target.as_mut_ptr()) };
}

/// # Safety
/// `cap` is within the remaining admitted byte range of this cursor.
pub(in crate::buffer) unsafe fn take_view<'a, T: buffer::raw::Segment>(
    parts: &mut Iter<'a, T>,
    cap: NonZero<usize>,
) -> storage::NonEmpty<buffer::View<'a, T>> {
    let mut view = unsafe { locate(&mut parts.location, parts.start) };
    let span = view.len();
    let len = span.min(cap.get());
    parts.start += len as u32;
    if len == span {
        parts.location.segment += 1;
        parts.location.start = parts.start;
    } else {
        view.proof = unsafe { view.proof.get_unchecked(..len) };
    }
    // SAFETY: a positive cap and the nonempty owner suffix yield a positive view.
    unsafe { buffer::raw::Source::nonempty(view) }
}

/// # Safety
/// The cursor has exactly `len` bytes remaining.
pub(in crate::buffer::segments) unsafe fn first_and_count<'a, T: buffer::raw::Segment>(
    parts: &mut Iter<'a, T>,
    len: NonZero<usize>,
) -> (storage::NonEmpty<buffer::View<'a, T>>, NonZero<u32>) {
    let first = unsafe { take_view(parts, len) };
    if parts.start == parts.end {
        return (first, NonZero::<u32>::MIN);
    }
    let past = if parts.end as usize == parts.location.len() {
        parts.location.queue.segments() as u32
    } else {
        let mut last = Cursor { ..parts.location };
        // SAFETY: the first view reached its owner's end; the final byte lies after it.
        let _ = unsafe { locate(&mut last, parts.end - 1) };
        last.segment + 1
    };
    // SAFETY: including the first owner gives a positive count within the ring length.
    let count = unsafe { NonZero::new_unchecked(past - parts.location.segment + 1) };
    (first, count)
}

pub(in crate::buffer::segments) fn next_view<'a, T: buffer::raw::Segment>(
    parts: &mut Iter<'a, T>,
) -> Option<storage::NonEmpty<buffer::View<'a, T>>> {
    let cap = NonZero::new(parts.remaining())?;
    // SAFETY: cap is the byte range's exact positive remainder.
    Some(unsafe { take_view(parts, cap) })
}
