use std::{mem::MaybeUninit, ptr};

use crate::{
    base::num::bounded,
    buffer::{
        bytes::bounded::{MAX, Value},
        storage::sealed::range,
        write,
    },
};

#[repr(transparent)]
pub struct Output([MaybeUninit<u8>]);

impl Output {
    pub fn from_mut(bytes: &mut [MaybeUninit<u8>]) -> &mut Self {
        unsafe { &mut *(ptr::from_mut(bytes) as *mut Self) }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.0.as_mut_ptr().cast()
    }

    /// Overwrites this array with a volatile store.
    pub fn wipe<const N: usize>(bytes: &mut [u8; N]) {
        // SAFETY: the exclusive array is writable for all N bytes.
        unsafe { zero(bytes) };
    }
}

/// # Safety
/// The target must be exclusively writable for N bytes.
pub(in crate::buffer::write) unsafe fn zero<const N: usize>(target: *mut [u8; N]) {
    if N != 0 {
        unsafe { ptr::write_volatile(target, [0; N]) };
    }
}

pub struct Retained<const N: usize> {
    bytes: [MaybeUninit<u8>; N],
    written: usize,
}

impl<const N: usize> Default for Retained<N> {
    fn default() -> Self {
        Self {
            bytes: [MaybeUninit::uninit(); N],
            written: 0,
        }
    }
}

impl<const N: usize> AsRef<[u8]> for Retained<N> {
    fn as_ref(&self) -> &[u8] {
        unsafe { range(self.bytes.as_ptr().cast(), 0, self.written) }
    }
}

impl<const N: usize> Retained<N> {
    pub fn writer(&mut self) -> write::raw::Slice<'_, &mut usize> {
        unsafe { write::raw::Slice::from_parts(&mut self.bytes, &mut self.written) }
    }

    pub fn truncate(&mut self, end: usize) {
        self.written = self.written.min(end);
    }

    pub fn written<const END: u32>(&self) -> bounded::raw::U32<0, END> {
        const { assert!(N <= END as usize) };
        unsafe { bounded::raw::U32::from_proven(self.written as u32) }
    }

    pub fn prefix(&self) -> Value<&[u8]> {
        const { assert!(N <= MAX) };
        Value(self.as_ref())
    }
}

const _: () = assert!(size_of::<Retained<16>>() == 16 + size_of::<usize>());
