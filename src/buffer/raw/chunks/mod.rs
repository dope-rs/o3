use crate::buffer::{self, segments::scatter::Take};

mod scatter;

/// Immutable scattered bytes with an exact length and borrowed cursor.
///
/// `chunks()` has `len()` remaining; offset cursors exist through the end.
pub trait Chunks {
    type Cursor<'data>: buffer::raw::Scatter<'data>
    where
        Self: 'data;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn len(&self) -> usize;
    fn chunks(&self) -> Self::Cursor<'_>;
    fn cursor(&self, offset: usize) -> Option<Self::Cursor<'_>> {
        buffer::raw::Scatter::seek(self.chunks(), offset)
    }

    /// Copies an exact array-sized suffix without changing the retained source.
    fn suffix<const N: usize>(&self) -> Option<[u8; N]> {
        let mut cursor = self.chunks();
        let skipped = buffer::raw::Scatter::remaining(&cursor).checked_sub(N)?;
        Take::<_>::new(&mut cursor, skipped).finish();
        let mut output = [0; N];
        let source = Take::<_>::new(&mut cursor, usize::MAX);
        // SAFETY: admission and exact traversal leave N bytes in the retained
        // source, disjoint from this exclusive array of the same length.
        unsafe {
            buffer::raw::IteratorExt::copy_to(
                source.map(|chunk| chunk.bytes()),
                output.as_mut_ptr(),
            );
        }
        Some(output)
    }
}
