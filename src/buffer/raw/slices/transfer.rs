use std::{iter, ptr};

use crate::buffer;

pub trait Transfer {
    /// # Safety
    /// `target` must retain exclusive writable storage for the complete byte sum,
    /// which must fit `usize`. Every source must be disjoint from that storage.
    unsafe fn copy_to(&self, target: *mut u8);
}

impl<T: Transfer + ?Sized> Transfer for &T {
    unsafe fn copy_to(&self, target: *mut u8) {
        // SAFETY: borrowing preserves the original sources and their complete extent.
        unsafe { T::copy_to(self, target) };
    }
}

impl Transfer for [u8] {
    unsafe fn copy_to(&self, target: *mut u8) {
        // SAFETY: the caller retains this source and its complete disjoint target.
        unsafe { ptr::copy_nonoverlapping(self.as_ptr(), target, self.len()) };
    }
}

impl<S: buffer::raw::Source + ?Sized, const N: usize> Transfer for [&S; N] {
    unsafe fn copy_to(&self, target: *mut u8) {
        let parts = self.iter().copied().map(S::as_ref);
        // SAFETY: each source retains its exact bytes and the caller admits their disjoint target.
        unsafe { buffer::raw::IteratorExt::copy_to(parts, target) };
    }
}

impl<I: Transfer> Transfer for (&[u8], I) {
    unsafe fn copy_to(&self, target: *mut u8) {
        // SAFETY: admission covers the prefix and remaining sources in order.
        unsafe {
            Transfer::copy_to(self.0, target);
            Transfer::copy_to(&self.1, target.add(self.0.len()));
        }
    }
}

impl<const P: usize, const N: usize> Transfer for ([u8; P], [&[u8]; N]) {
    unsafe fn copy_to(&self, target: *mut u8) {
        // SAFETY: admission includes the complete fixed prefix and every trailing source.
        unsafe { Transfer::copy_to(&(self.0.as_slice(), &self.1), target) };
    }
}

impl Transfer for (&[u8], usize, &[u8]) {
    unsafe fn copy_to(&self, target: *mut u8) {
        let records = iter::repeat_n(self.0, self.1).chain(iter::once(self.2));
        unsafe { buffer::raw::IteratorExt::copy_to(records, target) };
    }
}
