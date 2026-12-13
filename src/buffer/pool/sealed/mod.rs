use crate::buffer::{
    self,
    pool::{Span, owners},
    write,
};

pub(super) mod cursor;
mod drop;
pub(super) mod growing;
pub(super) mod repair;
pub(super) mod span;

/// # Safety
/// The admitted, disjoint source occupies exactly its length at `start`, after an initialized prefix.
unsafe fn write_at<K: buffer::raw::Backing, M, S, I: owners::Known + ?Sized>(
    span: &mut Span<K, M, S>,
    start: usize,
    src: &I,
) {
    let target = owners::raw::Ptr::data(span).as_ptr().wrapping_add(start);
    // SAFETY: the unchanged source fits in the disjoint slot range.
    unsafe { write::raw::publish((&mut span.len, target), src, start + src.len()) };
}

pub(in crate::buffer::pool) fn copy_in<K: buffer::raw::Backing, M, S, I: owners::Known + ?Sized>(
    mut span: Span<K, M, S>,
    src: &I,
) -> Span<K, M, S> {
    // SAFETY: fresh-slot admission covers the complete source.
    unsafe { write_at(&mut span, 0, src) };
    span
}
