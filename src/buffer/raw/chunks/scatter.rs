use crate::buffer::{
    self,
    segments::{self, queue, scatter},
};

unsafe impl<'a, T: buffer::raw::Retained> buffer::raw::Scatter<'a> for queue::Iter<'a, T> {
    fn remaining(&self) -> usize {
        self.remaining()
    }

    fn advance<const MAX: usize>(
        step: scatter::raw::Step<'_, 'a, Self, MAX>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        let view = queue::Iter::take_view(step).into_storage();
        buffer::raw::Chunk {
            bytes: view.as_slice(),
        }
    }
}

unsafe impl<'data> buffer::raw::Scatter<'data> for &'data [u8] {
    fn remaining(&self) -> usize {
        self.len()
    }

    fn advance<const MAX: usize>(
        step: scatter::raw::Step<'_, 'data, Self, MAX>,
    ) -> buffer::raw::Chunk<'data, MAX> {
        let (cursor, cap) = step.into_parts();
        let (bytes, suffix) = unsafe { cursor.split_at_unchecked(cap.get()) };
        *cursor = suffix;
        buffer::raw::Chunk { bytes }
    }
}

unsafe impl<'a, R: Copy> buffer::raw::Scatter<'a> for segments::raw::Cursor<'a, '_, R> {
    fn remaining(&self) -> usize {
        self.remaining()
    }

    fn advance<const MAX: usize>(
        step: scatter::raw::Step<'_, 'a, Self, MAX>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        let (cursor, cap) = step.into_parts();
        buffer::raw::Chunk {
            bytes: cursor.advance_run(cap.get()),
        }
    }
}
