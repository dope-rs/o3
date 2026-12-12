use crate::{
    alloc::{self, BoxSliceExt},
    depot::map::keyed::{Rows, Sealed, Store},
};

pub struct Fixed<T, const N: usize> {
    rows: Box<[T]>,
}

impl<T: alloc::Blank, const N: usize> Fixed<T, N> {
    pub(in crate::depot::map::keyed) fn try_new() -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: Box::try_blank(N)?,
        })
    }
}

impl<T, const N: usize> Sealed for Fixed<T, N> {}

impl<T, const N: usize> Rows<T> for Fixed<T, N> {
    fn rows(&self) -> &[T] {
        &self.rows
    }

    fn count(&self) -> usize {
        N
    }
}

impl<T, const N: usize> Store<T> for Fixed<T, N> {
    type Limit = ();

    fn rows_mut(&mut self) -> &mut [T] {
        &mut self.rows
    }
}
