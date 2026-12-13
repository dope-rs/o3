mod empty;
mod sealed;

pub(crate) use empty::Empty;

/// Exact allocation length retained through deallocation.
/// # Safety
/// A value and all its copies must always report the same construction length.
pub unsafe trait Extent: Copy {
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn len(&self) -> usize;
}
