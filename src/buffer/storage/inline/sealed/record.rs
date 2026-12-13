use std::{mem, num::NonZero, ptr, slice};

#[repr(C)]
pub struct Field<const H: usize> {
    head: [u8; H],
    value: NonZero<u16>,
    pad: [u8; size_of::<usize>() - size_of::<u16>()],
}

impl<const H: usize> Field<H> {
    pub const fn new(head: [u8; H], value: NonZero<u16>) -> Self {
        const {
            assert!(mem::offset_of!(Self, value) == H);
            assert!(size_of::<Self>() == H + size_of::<usize>());
        }
        Self {
            head,
            value,
            pad: [0; size_of::<usize>() - size_of::<u16>()],
        }
    }
}

impl<const H: usize> AsRef<[u8]> for Field<H> {
    fn as_ref(&self) -> &[u8] {
        unsafe { slice::from_raw_parts(ptr::from_ref(self).cast(), size_of::<Self>()) }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Record<const N: usize> {
    len: usize,
    bytes: [u8; N],
}

impl<const N: usize> Record<N> {
    pub const fn new<const USED: usize>(bytes: [u8; N]) -> Self {
        const { assert!(USED <= N) };
        Self {
            len: size_of::<usize>() + USED,
            bytes,
        }
    }
}

impl<const N: usize> AsRef<[u8]> for Record<N> {
    fn as_ref(&self) -> &[u8] {
        unsafe { slice::from_raw_parts(ptr::from_ref(self).cast(), self.len) }
    }
}
