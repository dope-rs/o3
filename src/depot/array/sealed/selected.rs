use std::ops::Deref;

use crate::{
    base::marker::ThreadBound,
    depot::array::{self, Len, Vacancy, sealed::Region},
};

pub struct Field<T> {
    pub value: Option<T>,
    pub retained: usize,
}

pub struct Selected<T, const N: usize> {
    rows: array::Vec<Field<T>, N>,
    current: Option<Vacancy<N>>,
    count: Len<N>,
    _bound: ThreadBound,
}

pub struct Pending<'a, T, const N: usize> {
    selection: &'a mut Selected<T, N>,
    field: Vacancy<N>,
}

impl<T, const N: usize> Default for Selected<T, N> {
    fn default() -> Self {
        let mut rows = array::Vec::new();
        while let Some(slot) = rows.vacancy() {
            slot.insert(Field {
                value: None,
                retained: 0,
            });
        }
        Self {
            rows,
            current: None,
            count: Len::ZERO,
            _bound: ThreadBound::NEW,
        }
    }
}

impl<T, const N: usize> Selected<T, N> {
    pub fn select(&mut self, index: Option<usize>) -> Option<usize> {
        match index {
            Some(at) if self.rows.get(at).is_some_and(|row| row.value.is_none()) => {
                self.current = Some(Len(at as u32).slot());
                Some(at)
            }
            _ => {
                self.current = None;
                None
            }
        }
    }

    pub fn pending(&mut self) -> Option<Pending<'_, T, N>> {
        let field = self.current.take()?;
        Some(Pending {
            selection: self,
            field,
        })
    }

    pub const fn retained(&self) -> usize {
        self.count.get()
    }

    pub fn edit(&mut self) -> &mut array::Vec<Field<T>, N> {
        self.current = None;
        self.count = Len::ZERO;
        &mut self.rows
    }
}

impl<T, const N: usize> Deref for Selected<T, N> {
    type Target = [Field<T>];

    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

impl<T, const N: usize> Pending<'_, T, N> {
    pub fn insert(self, value: T, retain: bool) {
        let at = self.field.index();
        let Selected { rows, count, .. } = self.selection;
        if retain {
            Region(&mut rows[..], count.get()).write().retained = at;
            *count = count.slot().commit();
        }
        Region(&mut rows[..], at).write().value = Some(value);
    }
}
