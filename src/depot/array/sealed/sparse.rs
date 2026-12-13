use std::mem::MaybeUninit;

use crate::{base::marker::ThreadBound, depot::array::Index};

pub struct Sparse<'a, T: Copy, const N: usize> {
    slots: &'a mut [MaybeUninit<T>; N],
    bits: u32,
    _bound: ThreadBound,
}

impl<'a, T: Copy, const N: usize> Sparse<'a, T, N> {
    pub const fn new(slots: &'a mut [MaybeUninit<T>; N]) -> Self {
        const { assert!(N <= u32::BITS as usize) };
        Self {
            slots,
            bits: 0,
            _bound: ThreadBound::NEW,
        }
    }

    pub fn insert(&mut self, index: Index<N>, value: T) -> Option<T> {
        let bit = 1 << index.index();
        let slot = index.get_mut(self.slots);
        if self.bits & bit != 0 {
            return Some(unsafe { slot.assume_init_read() });
        }
        slot.write(value);
        self.bits |= bit;
        None
    }

    pub const fn bits(&self) -> u32 {
        self.bits
    }
}
