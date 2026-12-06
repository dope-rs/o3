use std::{cell, mem, num::NonZero, ptr, slice};

use crate::buffer::{
    self, bytes,
    pool::{self, Span, borrowed, owners, state},
    resident::write::Cause,
    storage,
    write::consume::Error,
};
use crate::{alloc, alloc::array};

pub(super) fn split_mut<'a, const SUFFIX: usize>(
    selected: &'a mut borrowed::Slice<'_, SUFFIX>,
) -> (&'a mut [u8], &'a mut [u8; SUFFIX]) {
    let prefix = selected.len().wrapping_sub(SUFFIX);
    // SAFETY: Source admitted SUFFIX within this exclusive initialized range.
    unsafe {
        (
            buffer::raw::range_mut(selected.data, 0, prefix),
            &mut *selected.data.add(prefix).cast::<[u8; SUFFIX]>(),
        )
    }
}

pub(super) fn try_frame<'a, 'pool>(
    selected: &'a mut borrowed::Slice<'pool>,
    prefix: &[u8],
    suffix: usize,
) -> Result<borrowed::Frame<'a, 'pool>, borrowed::Error> {
    let start = (selected.data.addr() - selected.span.slots.data(selected.span.key).addr()) as u32;
    if prefix.len() > start as usize {
        return Err(borrowed::Error::Prefix {
            requested: prefix.len(),
            available: start,
        });
    }
    let spare = selected.span.capacity().get() - start - selected.span.len;
    if suffix > spare as usize {
        return Err(borrowed::Error::Suffix {
            requested: suffix,
            available: spare,
        });
    }
    // SAFETY: each end was admitted on the same exclusive slot. Only the header is written here.
    unsafe { buffer::raw::Transfer::copy_to(prefix, selected.data.sub(prefix.len())) };
    Ok(borrowed::Frame {
        payload: selected,
        prefix: prefix.len() as u32,
        suffix: suffix as u32,
    })
}

pub(in crate::buffer::pool) fn into_shared<K: buffer::raw::Backing, M, S>(
    span: Span<K, M, S>,
    start: usize,
) -> storage::Shared<Option<owners::Edge<K, M>>> {
    let Some(len) = NonZero::new(span.len().saturating_sub(start)) else {
        return storage::Shared::empty(None);
    };
    // SAFETY: a nonempty suffix lies entirely within this consumed span's initialized prefix.
    unsafe { into_nonempty(span, start, len) }
}

/// # Safety
/// `start..start + len` is initialized within the consumed span's retained
/// capacity, with no conflicting live loans. The span owns the range's slot edge.
pub(in crate::buffer) unsafe fn into_nonempty<K: crate::buffer::raw::Backing, M, S>(
    span: Span<K, M, S>,
    start: usize,
    len: NonZero<usize>,
) -> storage::Shared<Option<owners::Edge<K, M>>> {
    // SAFETY: the consumed span retains this exact nonempty in-bounds range.
    let data = unsafe { span.slots.data(span.key).add(start) };
    // SAFETY: pool allocation data is non-null.
    let data = unsafe { ptr::NonNull::new_unchecked(data) };
    let edge = Some(owners::Edge::from(span));
    // SAFETY: edge retains the exact live slot containing this initialized
    // range and is installed atomically with its extent.
    unsafe { storage::raw::Extent::new(data, len.get()).bind(edge) }
}

/// # Safety
/// The admitted, disjoint source occupies exactly `added` bytes at `start`, after an initialized prefix.
unsafe fn write_at<K: buffer::raw::Backing, M, S, I: buffer::raw::Transfer + ?Sized>(
    span: &mut Span<K, M, S>,
    start: usize,
    src: &I,
    added: usize,
) -> *mut u8 {
    // SAFETY: the admitted range belongs to this live slot.
    let target = unsafe { span.slots.data(span.key).add(start) };
    // SAFETY: the unchanged source fits in the disjoint slot range.
    unsafe { src.copy_to(target) };
    span.len = (start + added) as u32;
    target
}

pub(in crate::buffer::pool) fn commit<I: buffer::raw::Transfer, L, M>(
    append: pool::Append<'_, I, L, M>,
) where
    owners::Plain<L>: buffer::raw::Backing,
{
    let span = append.target;
    // SAFETY: Append owns the checked destination and the measured source together.
    unsafe { write_at(span, span.len(), append.input.input(), append.input.len()) };
}

pub(in crate::buffer::pool) fn fill<
    'a,
    const CAP: usize,
    const LEFT: usize,
    const MAX: usize,
    const NEXT: usize,
>(
    fill: pool::Fill<'a, CAP, LEFT>,
    src: bytes::Prefix<'_, MAX>,
) -> (pool::Fill<'a, CAP, NEXT>, &'a mut [u8]) {
    const { assert!(MAX <= LEFT && NEXT == LEFT - MAX) }
    let span = &mut fill.target.lease;
    let src = src.as_slice();
    // SAFETY: the static transition admits MAX bytes and every later write
    // starts strictly after this newly initialized, exclusively lent region.
    let bytes = unsafe {
        let data = write_at(span, span.len(), src, src.len());
        slice::from_raw_parts_mut(data, src.len())
    };
    (
        pool::Fill {
            target: fill.target,
        },
        bytes,
    )
}

/// # Safety
/// `head` and `len` partition the initialized prefix of this exclusively owned slot.
unsafe fn move_tail(data: *mut u8, head: &mut u32, len: usize) {
    // SAFETY: the initialized source and its destination may overlap.
    unsafe { ptr::copy(data.add(mem::take(head) as usize), data, len) };
}

pub(in crate::buffer::pool) fn compact<L, M>(cursor: &mut pool::Cursor<L, M>)
where
    owners::Plain<L>: buffer::raw::Backing,
{
    if cursor.head != 0 {
        let len = cursor.len();
        let span = &mut cursor.lease;
        // SAFETY: this plain cursor exclusively owns the initialized span.
        unsafe { move_tail(span.slots.data(span.key), &mut cursor.head, len) };
        span.len = len as u32;
    }
}

pub(in crate::buffer::pool) fn view<L, M>(cursor: &pool::Cursor<L, M>) -> &[u8]
where
    owners::Plain<L>: buffer::raw::Backing,
{
    // SAFETY: consumption keeps the cursor head within its initialized span.
    unsafe {
        cursor
            .lease
            .as_slice()
            .get_unchecked(cursor.head as usize..)
    }
}

pub(in crate::buffer::pool) fn view_mut<L, M>(cursor: &mut pool::Cursor<L, M>) -> &mut [u8]
where
    owners::Plain<L>: buffer::raw::Backing,
{
    // SAFETY: this same initialized suffix is exclusively borrowed.
    unsafe {
        cursor
            .lease
            .as_mut_slice()
            .get_unchecked_mut(cursor.head as usize..)
    }
}

pub(in crate::buffer) fn try_extend<'d, I: buffer::raw::Transfer>(
    (span, head): (&mut Span<owners::Resident<'d>>, &mut u32),
    slab: Option<&pool::Pool<state::Uninit, owners::Resident<'d>>>,
    input: &owners::Measured<I>,
) -> Result<(), Cause> {
    let added = input.len();
    let cap = span.capacity().get() as usize;
    let mut start = span.len();
    if let Err(tail) = Error::check(added, cap - start) {
        start -= *head as usize;
        Error::check(added, cap - start).map_err(Cause::Capacity)?;
        if !crate::mem::raw::Edge::is_unique(span.slots.slot(span.key)) {
            let slab = slab.ok_or(Cause::Shared(tail))?;
            let next = slab.acquire().ok_or(Cause::Rotation(tail))?;
            // SAFETY: the original span retains the initialized suffix.
            let bytes = unsafe { span.as_slice().get_unchecked(*head as usize..) };
            let next = copy_in(next, (bytes, input.input()), start + added);
            *head = 0;
            *span = next;
            return Ok(());
        }
        // SAFETY: the unique slot permits moving the live suffix over its prefix.
        unsafe { move_tail(span.slots.data(span.key), head, start) };
    }
    // SAFETY: admission covers the available suffix after any unique compaction.
    unsafe { write_at(span, start, input.input(), added) };
    Ok(())
}

pub(in crate::buffer::pool) fn copy_in<K: buffer::raw::Backing, M, S, I: buffer::raw::Transfer>(
    mut span: Span<K, M, S>,
    src: I,
    len: usize,
) -> Span<K, M, S> {
    // SAFETY: fresh-slot admission covers the complete source.
    unsafe { write_at(&mut span, 0, &src, len) };
    span
}

pub(in crate::buffer::pool) fn release<K: buffer::raw::Backing, M, S>(span: &mut Span<K, M, S>) {
    // SAFETY: Span::drop transfers this exact live slot edge once.
    unsafe { owners::raw::Slot::release(span.slots.ptr(span.key), span.slots, span.key) };
}

pub(super) fn try_groups(
    plan: pool::Layout,
    first: Option<pool::NonEmpty>,
) -> Result<pool::Growing, alloc::Exhausted> {
    let groups = array::Plan::from(pool::Growing::count(plan, first))
        .try_allocate(())?
        .repeat_with(|| cell::Cell::new(mem::MaybeUninit::uninit()));
    let pool = pool::Growing {
        groups,
        plan,
        allocated: cell::Cell::new(0),
        initialized: cell::Cell::new(0),
        hint: cell::Cell::new(0),
    };
    if let Some(first) = first {
        insert(&pool, pool::Pool::try_from(first.into_layout())?);
    }
    Ok(pool)
}

pub(super) fn acquire_group(
    growing: &pool::Growing,
) -> Result<Option<pool::Span>, alloc::Exhausted> {
    loop {
        let groups = groups(growing);
        let hint = usize::from(growing.hint.get());
        if let Some(group) = groups.get(hint)
            && let Some(span) = group.core.acquire()
        {
            return Ok(Some(span));
        }
        for (index, group) in groups.iter().enumerate() {
            if index != hint
                && let Some(span) = group.core.acquire()
            {
                growing.hint.set(index as u8);
                return Ok(Some(span));
            }
        }
        let before = growing.allocated.get();
        let Some(layout) = growing.plan.next(before as usize) else {
            return Ok(None);
        };
        let seed = owners::raw::Block::<owners::Plain, state::Uninit>::try_seed(layout)?;
        let span = seed.take();
        let group = pool::Pool { core: span.slots };
        if growing.allocated.get() != before {
            continue;
        }
        insert(growing, group);
        return Ok(Some(span));
    }
}

/// The initialized group pointers occupy a permanent prefix of the reserved table.
fn group_ptrs(growing: &pool::Growing) -> *mut [pool::Pool] {
    ptr::slice_from_raw_parts_mut(
        growing.groups.as_ptr().cast_mut().cast(),
        growing.initialized.get() as usize,
    )
}

pub(super) fn groups(growing: &pool::Growing) -> &[pool::Pool] {
    // SAFETY: insert only appends; published groups stay live and never move.
    unsafe { &*group_ptrs(growing) }
}

fn insert(growing: &pool::Growing, pool: pool::Pool) {
    let slots = pool.slots() as u32;
    let index = growing.initialized.get();
    // SAFETY: the nonempty first group and subsequent Layout::next steps
    // at least double the allocated count until its last bounded group.
    // count reserves the exact bound of at most 33 groups; try_acquire also checks
    // its admission survived allocator reentry. Each insertion owns the
    // next vacant cell without relocating readers.
    unsafe {
        growing
            .groups
            .get_unchecked(usize::from(index))
            .set(mem::MaybeUninit::new(pool));
    }
    growing.allocated.set(growing.allocated.get() + slots);
    growing.initialized.set(index + 1);
    growing.hint.set(index);
}

pub(super) fn clear_groups(growing: &mut pool::Growing) {
    // SAFETY: the exclusive owner destroys its entire initialized prefix exactly once.
    unsafe { ptr::drop_in_place(group_ptrs(growing)) };
}
