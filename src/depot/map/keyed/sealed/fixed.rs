use crate::{
    alloc,
    depot::map::keyed::{Rows, Sealed, Store},
};

pub struct Fixed<T, const N: usize> {
    rows: Box<[T]>,
}

impl<T, const N: usize> Fixed<T, N> {
    pub(in crate::depot::map::keyed) fn try_new() -> Result<Self, alloc::Error>
    where
        T: alloc::Blank,
    {
        const { assert!(N.is_power_of_two()) };
        Ok(Self {
            rows: alloc::Global.try_blank(N)?,
        })
    }
}

impl<T, const N: usize> Sealed for Fixed<T, N> {}

impl<T, const N: usize> AsRef<[T]> for Fixed<T, N> {
    fn as_ref(&self) -> &[T] {
        &self.rows
    }
}

impl<T, const N: usize> AsMut<[T]> for Fixed<T, N> {
    fn as_mut(&mut self) -> &mut [T] {
        &mut self.rows
    }
}

impl<T, const N: usize> Rows<T> for Fixed<T, N> {
    fn count(&self) -> usize {
        N
    }
}

impl<T, const N: usize> Store<T> for Fixed<T, N> {
    type Limit = ();
}
