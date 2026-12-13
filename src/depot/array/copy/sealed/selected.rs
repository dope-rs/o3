use std::ptr;

use crate::{
    base::marker::ThreadBound,
    depot::array::{self, Index, Len, copy},
};

type Pick<P, const N: usize> = Option<(Index<N>, P)>;

pub struct Selected<T: Copy, P: Copy, const N: usize> {
    values: copy::Vec<T, N>,
    pick: Pick<P, N>,
    _bound: ThreadBound,
}

pub struct Scan<'a, T: Copy, P: Copy, const N: usize> {
    sift: copy::Sift<'a, T, N>,
    source: Pick<P, N>,
    target: &'a mut Pick<P, N>,
}

pub struct Marked<'a, T, P, const N: usize> {
    item: copy::Item<'a, T>,
    mark: Option<(P, &'a mut Pick<P, N>)>,
}

impl<T: Copy, P: Copy, const N: usize> Default for Selected<T, P, N> {
    fn default() -> Self {
        let () = Index::<N>::VALID;
        Self {
            values: copy::Vec::new(),
            pick: None,
            _bound: ThreadBound::NEW,
        }
    }
}

impl<T: Copy, P: Copy, const N: usize> Selected<T, P, N> {
    pub fn as_slice(&self) -> &[T] {
        &self.values
    }

    pub fn vacancy(&mut self) -> Option<array::Vacant<'_, T, N>> {
        self.values.vacancy()
    }

    pub fn reserve_min<K: Ord + ?Sized>(&mut self, tag: P)
    where
        T: AsRef<K>,
    {
        if self.pick.is_some() {
            return;
        }
        let mut rows = self.values.iter().zip(self.values.extent().positions());
        let Some(mut best) = rows.next() else { return };
        for row in rows {
            if row.0.as_ref() < best.0.as_ref() {
                best = row;
            }
        }
        self.pick = Some((best.1.into(), tag));
    }

    pub fn selected(&self) -> Option<(P, &T)> {
        let (index, tag) = self.pick?;
        Some((tag, unsafe {
            index.get(&self.values.entries).assume_init_ref()
        }))
    }

    pub fn selected_mut(&mut self) -> Option<(&mut P, &mut T)> {
        let (index, tag) = self.pick.as_mut()?;
        Some((tag, unsafe {
            index.get_mut(&mut self.values.entries).assume_init_mut()
        }))
    }

    pub fn deselect(&mut self) {
        self.pick = None;
    }

    pub fn remove(&mut self) {
        let Some((index, _)) = self.pick.take() else {
            return;
        };
        let last = self.values.len.0 - 1;
        unsafe {
            let slot = self.values.entries.as_mut_ptr().add(index.index());
            ptr::copy(slot.add(1), slot, last as usize - index.index());
        }
        self.values.len = Len(last);
    }

    pub fn sift(&mut self) -> Scan<'_, T, P, N> {
        Scan {
            sift: self.values.sift(),
            source: self.pick.take(),
            target: &mut self.pick,
        }
    }
}

impl<T: Copy, P: Copy, const N: usize> Scan<'_, T, P, N> {
    pub fn row(&mut self) -> Option<Marked<'_, T, P, N>> {
        let item = self.sift.row()?;
        let mark = match self.source {
            Some((index, tag)) if index.index() == item.prior.len() => {
                Some((tag, &mut *self.target))
            }
            _ => None,
        };
        Some(Marked { item, mark })
    }
}

impl<T: Copy, P, const N: usize> Marked<'_, T, P, N> {
    pub fn get(&self) -> &T {
        self.item.get()
    }

    pub fn is_selected(&self) -> bool {
        self.mark.is_some()
    }

    pub fn keep(self) {
        if let Some((tag, target)) = self.mark {
            *target = Some((Len::<N>(*self.item.kept as u32).slot().into(), tag));
        }
        self.item.keep();
    }
}
