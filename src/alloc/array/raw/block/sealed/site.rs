use std::{mem, ptr};

use crate::alloc::array;

pub trait Site: Sized {
    type Item;
    type Place: array::raw::Place<Item = Self::Item>;
    type Full;

    fn extent(&self) -> usize;

    fn place(&mut self) -> Self::Place;

    fn settle(self, filled: array::raw::Filled<Self>) -> Self::Full;
}

impl<'a, T> Site for &'a mut [mem::MaybeUninit<T>] {
    type Item = T;
    type Place = ptr::NonNull<T>;
    type Full = &'a mut [T];

    fn extent(&self) -> usize {
        self.len()
    }

    fn place(&mut self) -> ptr::NonNull<T> {
        ptr::NonNull::from(&mut **self).cast()
    }

    fn settle(self, _: array::raw::Filled<Self>) -> &'a mut [T] {
        unsafe { self.assume_init_mut() }
    }
}

impl<'a, T, const N: usize> Site for &'a mut [mem::MaybeUninit<T>; N] {
    type Item = T;
    type Place = ptr::NonNull<T>;
    type Full = &'a mut [T; N];

    fn extent(&self) -> usize {
        N
    }

    fn place(&mut self) -> ptr::NonNull<T> {
        ptr::NonNull::from(&mut **self).cast()
    }

    fn settle(self, _: array::raw::Filled<Self>) -> &'a mut [T; N] {
        unsafe { &mut *ptr::from_mut(self).cast() }
    }
}
