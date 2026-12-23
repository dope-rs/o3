use crate::{proof::capacity, store::layout};
use std::{iter, slice};

pub(crate) struct Round<T>(Box<[Option<T>]>);

type Cells<'a, T> = slice::IterMut<'a, Option<T>>;

pub(crate) struct Trail<'a, T>(iter::Chain<Cells<'a, T>, Cells<'a, T>>);

impl<'a, T> Iterator for Trail<'a, T> {
    type Item = &'a mut Option<T>;

    fn next(&mut self) -> Option<&'a mut Option<T>> {
        self.0.next()
    }
}

impl<T> Round<T> {
    pub(crate) fn new(radius: capacity::Radius) -> Result<Self, layout::Starved> {
        use crate::store::vector::Pile;
        let count = radius.count();
        let mut cells = Pile::reserve(count)?;
        for _ in 0..count.get().get() {
            cells.push(None);
        }
        Ok(Self(cells.into_boxed_slice()))
    }

    pub(crate) const fn mask(&self) -> usize {
        self.0.len().wrapping_sub(1)
    }

    pub(crate) fn spot(&self, at: u64) -> &Option<T> {
        // SAFETY: `new` pushed one cell at least, the mask is the number of the last one
        unsafe { self.0.get_unchecked(at as usize & self.mask()) }
    }

    /// the cell of this number, and all others behind it once around
    pub(crate) fn part(&mut self, at: u64) -> (&mut Option<T>, Trail<'_, T>) {
        let at = at as usize & self.mask();
        // SAFETY: `new` pushed one cell at least, the mask is the number of the last one
        let (front, cell, back) = unsafe {
            let (front, rest) = self.0.split_at_mut_unchecked(at);
            let (cell, back) = rest.split_at_mut_unchecked(1);
            (front, cell.get_unchecked_mut(0), back)
        };
        (cell, Trail(back.iter_mut().chain(front)))
    }
}
