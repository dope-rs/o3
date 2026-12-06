use crate::base::marker::ThreadBound;

/// A searched insertion position retaining its original vector exclusively.
#[derive(Debug)]
#[must_use = "insert a value or abandon the searched position"]
pub struct Gap<'a, T> {
    values: &'a mut Vec<T>,
    index: usize,
    _bound: ThreadBound,
}

impl<'a, T> Gap<'a, T> {
    /// Retains the partition point and owner from one search of the current slice.
    pub fn partition(values: &'a mut Vec<T>, before: impl FnMut(&T) -> bool) -> Self {
        let index = values.partition_point(before);
        Self {
            values,
            index,
            _bound: ThreadBound::NEW,
        }
    }

    pub const fn index(&self) -> usize {
        self.index
    }

    pub fn tail(&self) -> &[T] {
        &self.values[self.index..]
    }

    /// Inserts without allocating, returning the value unchanged when full.
    pub fn try_insert(self, value: T) -> Result<(), T> {
        if self.values.len() == self.values.capacity() {
            return Err(value);
        }
        self.values.insert(self.index, value);
        Ok(())
    }
}
