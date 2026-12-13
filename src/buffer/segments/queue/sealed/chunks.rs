use crate::buffer::{
    self,
    segments::queue::{Fifo, Iter, Slice},
};

impl<T: buffer::raw::Retained> buffer::raw::Chunks for Fifo<T> {
    type Cursor<'a>
        = Iter<'a, T>
    where
        Self: 'a;

    fn len(&self) -> usize {
        self.len as usize
    }

    fn chunks(&self) -> Iter<'_, T> {
        Iter::new(self.cursor(), 0, self.len)
    }

    fn cursor(&self, offset: usize) -> Option<Iter<'_, T>> {
        self.chunks().start_at(offset)
    }
}

impl<T: buffer::raw::Retained> buffer::raw::Chunks for Slice<'_, T> {
    type Cursor<'a>
        = Iter<'a, T>
    where
        Self: 'a;

    fn len(&self) -> usize {
        (self.end - self.start) as usize
    }

    fn chunks(&self) -> Iter<'_, T> {
        Iter::new(self.queue.cursor(), self.start, self.end)
    }

    fn cursor(&self, offset: usize) -> Option<Iter<'_, T>> {
        self.chunks().start_at(offset)
    }
}
