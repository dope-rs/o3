//! Fixed-capacity arrays specialized for [`Copy`] elements.

use crate::depot::array::Len;

mod sealed;
pub use sealed::{
    iter::IntoIter,
    selected::{Marked, Scan, Selected},
    vec::Vec,
};

pub struct Sift<'a, T: Copy, const N: usize> {
    values: &'a mut Vec<T, N>,
    read: usize,
    kept: usize,
}

pub struct Item<'a, T> {
    prior: &'a mut [T],
    value: &'a T,
    kept: &'a mut usize,
}

impl<T: Copy, const N: usize> Sift<'_, T, N> {
    pub fn row(&mut self) -> Option<Item<'_, T>> {
        let (prior, rest) = self.values.split_at_mut(self.read);
        let value = rest.first()?;
        self.read += 1;
        Some(Item {
            prior,
            value,
            kept: &mut self.kept,
        })
    }
}

impl<T: Copy, const N: usize> Drop for Sift<'_, T, N> {
    fn drop(&mut self) {
        self.values.len = Len(self.kept as u32);
    }
}

impl<T: Copy> Item<'_, T> {
    pub fn get(&self) -> &T {
        self.value
    }

    pub fn keep(self) {
        if let Some(hole) = self.prior.get_mut(*self.kept) {
            *hole = *self.value;
        }
        *self.kept += 1;
    }
}
