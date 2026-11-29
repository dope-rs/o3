use crate::buffer::{
    pool::{Span, owners},
    storage,
};

/// # Safety
/// `start..start + len` is initialized within the consumed span's retained
/// capacity, with no conflicting live loans. The span owns the range's slot edge.
pub(in crate::buffer::pool) unsafe fn into_shared<K: crate::buffer::raw::Backing, M, S>(
    span: Span<K, M, S>,
    start: usize,
    len: usize,
) -> storage::Shared<owners::Edge<K, M>> {
    let Some(len) = std::num::NonZero::new(len) else {
        return storage::Shared::empty(None);
    };
    // SAFETY: the original range admission and ownership are unchanged.
    unsafe { into_nonempty(span, start, len) }
}

/// # Safety
/// `start..start + len` is initialized within the consumed span's retained
/// capacity, with no conflicting live loans. The span owns the range's slot edge.
pub(in crate::buffer) unsafe fn into_nonempty<K: crate::buffer::raw::Backing, M, S>(
    span: Span<K, M, S>,
    start: usize,
    len: std::num::NonZero<usize>,
) -> storage::Shared<owners::Edge<K, M>> {
    use std::ptr;

    // SAFETY: the consumed span retains this exact nonempty in-bounds range.
    let data = unsafe { span.data().add(start) };
    // SAFETY: pool allocation data is non-null.
    let data = unsafe { ptr::NonNull::new_unchecked(data) };
    let edge = Some(span.into_edge());
    // SAFETY: edge retains the exact live slot containing this initialized
    // range and is installed atomically with its extent.
    unsafe { storage::Shared::from_raw(data, len.get(), edge) }
}
