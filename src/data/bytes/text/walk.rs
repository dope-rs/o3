use crate::data::bytes::text::row;
use std::vec;

/// the texts of a `Sorted` in their order
pub struct Walk<'a, V>(pub(super) vec::IntoIter<row::Row<'a, V>>);

impl<'a, V> Iterator for Walk<'a, V> {
    type Item = (&'a str, V);

    fn next(&mut self) -> Option<(&'a str, V)> {
        let row = self.0.next()?;
        Some((row.text, row.value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}
