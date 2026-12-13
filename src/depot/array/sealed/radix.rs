use crate::depot::{array::init::Prefix, capacity::Key};
use std::{
    mem::{self, MaybeUninit},
    slice,
};

pub struct Radix<const N: usize> {
    slots: [u16; 256],
    digits: [MaybeUninit<u8>; N],
}

impl<const N: usize> Radix<N> {
    pub fn sort<'rows, T>(
        indices: &mut Prefix<'_, '_, Key<'rows, u8>, N>,
        rows: &Prefix<'_, 'rows, T, N>,
        key: impl Fn(&T) -> u64,
    ) {
        let values = indices.as_mut_slice();
        let len = values.len();
        if len < 2 || values.is_sorted_by_key(|&index| key(rows.get(index))) {
            return;
        }
        if let [left, right] = values {
            mem::swap(left, right);
            return;
        }

        let mut pass = Self {
            slots: [0; 256],
            digits: [MaybeUninit::uninit(); N],
        };
        let digits = unsafe { pass.digits.get_unchecked_mut(..len) };
        let mut scratch = [MaybeUninit::<Key<'rows, u8>>::uninit(); N];
        let original = values.as_mut_ptr().cast::<MaybeUninit<_>>();
        let mut input = original;
        let mut target = scratch.as_mut_ptr();
        let mut varying = 0;
        let mut shift = 0;
        loop {
            let source = unsafe { slice::from_raw_parts(input, len).assume_init_ref() };
            let mut common = u64::MAX;
            let mut used = 0;
            for (&index, byte) in source.iter().zip(&mut *digits) {
                let id = key(rows.get(index));
                let digit = (id >> shift) as u8;
                byte.write(digit);
                pass.slots[usize::from(digit)] += 1;
                common &= id;
                used |= id;
            }
            if shift == 0 {
                varying = used ^ common;
            }
            let first = (common >> shift) as u8;
            let last = (used >> shift) as u8;
            if first != last {
                let mut start = 0;
                for byte in first..=last {
                    let slot = &mut pass.slots[usize::from(byte)];
                    let count = *slot;
                    *slot = start;
                    start += count;
                }
                let counted = unsafe { digits.assume_init_ref() };
                for (&index, &digit) in source.iter().zip(counted) {
                    let slot = &mut pass.slots[usize::from(digit)];
                    unsafe { (*target.add(usize::from(*slot))).write(index) };
                    *slot += 1;
                }
                mem::swap(&mut input, &mut target);
            }
            varying &= !(0xff_u64 << shift);
            if varying == 0 {
                break;
            }
            for byte in first..=last {
                pass.slots[usize::from(byte)] = 0;
            }
            shift = varying.trailing_zeros() & !7;
        }
        if input != original {
            unsafe { input.copy_to_nonoverlapping(original, len) };
        }
    }
}
