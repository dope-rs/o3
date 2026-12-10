/// Slice operations that retain the boundary discovered in their original owner.
pub trait Ext<T> {
    fn split_while(&self, test: impl FnMut(&T) -> bool) -> (&[T], &[T]);
}

impl<T> Ext<T> for [T] {
    fn split_while(&self, mut test: impl FnMut(&T) -> bool) -> (&[T], &[T]) {
        let end = self
            .iter()
            .position(|value| !test(value))
            .unwrap_or(self.len());
        self.split_at(end)
    }
}
