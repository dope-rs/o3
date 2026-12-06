use std::{mem::MaybeUninit, num::NonZero};

use crate::{
    buffer::{
        self, segments,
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

pub(super) fn seek<T: buffer::raw::Segment>(
    cursor: &mut Cursor<'_, T>,
    offset: usize,
) -> Result<(), Bounds> {
    let offset = cursor.end(offset, 0)?;
    if offset as usize == cursor.len() {
        cursor.segment = cursor.queue.segments() as u32;
        cursor.start = offset;
    } else if offset != cursor.start {
        // SAFETY: admission put this offset inside the retained queue.
        let _ = unsafe { locate(cursor, offset) };
    }
    Ok(())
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
    let Some(cap) = NonZero::new(N) else {
        return &[0; N];
    };
    // SAFETY: the array owns exactly N bytes.
    let first = unsafe { take_view(&mut array.source, cap) }
        .into_storage()
        .as_slice();
    if let Some(bytes) = first.first_chunk() {
        return bytes;
    }
    let ptr = target.as_mut_ptr().cast::<u8>();
    // SAFETY: first and the remaining cursor partition exactly N initialized
    // source bytes, disjoint from the exclusive uninitialized target.
    unsafe {
        buffer::raw::Transfer::copy_to(first, ptr);
        buffer::raw::IteratorExt::copy_to(array.source, ptr.add(first.len()));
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
    let len = view.len().min(cap.get());
    parts.start += len as u32;
    if len == view.len() {
        parts.location.segment += 1;
        parts.location.start = parts.start;
    } else {
        view.proof = unsafe { view.proof.get_unchecked(..len) };
    }
    // SAFETY: a positive cap and the nonempty owner suffix yield a positive view.
    unsafe { buffer::raw::Source::nonempty(view) }
}

pub(in crate::buffer::segments) fn owner_count<T: buffer::raw::Segment>(
    parts: &mut Iter<'_, T>,
) -> segments::Count {
    if parts.start == parts.end {
        return segments::Count::EMPTY;
    }
    if parts.start != parts.location.start {
        // SAFETY: the range is nonempty, so its start is inside a live owner.
        let _ = unsafe { locate(&mut parts.location, parts.start) };
    }
    let past = if parts.end as usize == parts.location.len() {
        parts.location.queue.segments() as u32
    } else {
        let mut last = Cursor { ..parts.location };
        // SAFETY: the final included byte is at or beyond the first owner's floor.
        let _ = unsafe { locate(&mut last, parts.end - 1) };
        last.segment + 1
    };
    segments::Count::new(past - parts.location.segment)
}

pub(in crate::buffer::segments) fn next_view<'a, T: buffer::raw::Segment>(
    parts: &mut Iter<'a, T>,
) -> Option<storage::NonEmpty<buffer::View<'a, T>>> {
    let cap = NonZero::new(parts.remaining())?;
    // SAFETY: cap is the byte range's exact positive remainder.
    Some(unsafe { take_view(parts, cap) })
}
