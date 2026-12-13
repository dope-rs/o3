use std::{marker::PhantomData, ptr::NonNull};

use crate::depot::array::{self, Vacancy, copy};

#[derive(Clone, Copy)]
pub struct Cycle<T: Copy, K: Copy, const N: usize>(copy::Vec<array::raw::Row<T, K>, N>);

impl<T: Copy, K: Copy, const N: usize> Cycle<T, K, N> {
    pub fn new(values: &copy::Vec<T, N>) -> Option<Self>
    where
        K: From<Vacancy<N>>,
    {
        const { assert!(N <= i8::MAX as usize + 1) };
        let last = values.extent().get().checked_sub(1)?;
        let mut rows = copy::Vec::new();
        let mut fill = rows.map_from(values);
        while let Some(((slot, &value), out)) = fill.row() {
            out.insert(array::raw::Row {
                value,
                step: if slot.index() == last {
                    -(last as i8)
                } else {
                    1
                },
                index: K::from(slot),
            });
        }
        Some(Self(rows))
    }

    pub const fn entries(&self) -> &copy::Vec<array::raw::Row<T, K>, N> {
        &self.0
    }

    pub fn first(&self) -> array::raw::Selected<'_, T, K> {
        array::raw::Selected {
            row: NonNull::from_ref(&*self.0).cast(),
            cycle: PhantomData,
        }
    }
}
