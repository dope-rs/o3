use std::num::NonZero;

use crate::{alloc, base::marker::ThreadBound};

mod vecext;

/// One admitted insertion held by the original vector's exclusive loan.
pub struct Vacant<'a, T>(&'a mut Vec<T>, ThreadBound);

impl<'a, T> Vacant<'a, T> {
    pub fn try_one<const GEOMETRIC: bool>(values: &'a mut Vec<T>) -> Result<Self, alloc::Error> {
        Self::try_spare::<GEOMETRIC>(values, NonZero::<usize>::MIN)
    }

    pub fn try_spare<const GEOMETRIC: bool>(
        values: &'a mut Vec<T>,
        extra: NonZero<usize>,
    ) -> Result<Self, alloc::Error> {
        alloc::raw::Layout::<T>::try_grow::<GEOMETRIC>(values, extra.get())?;
        Ok(Self(values, ThreadBound::NEW))
    }

    pub fn spare(values: &'a mut Vec<T>) -> Option<Self> {
        if values.len() == values.capacity() {
            return None;
        }
        Some(Self(values, ThreadBound::NEW))
    }

    pub fn new(values: &'a mut Vec<T>) -> Self {
        Self(values, ThreadBound::NEW)
    }

    pub fn insert(self, value: T) {
        let Self(values, _bound) = self;
        values.push(value);
    }
}
