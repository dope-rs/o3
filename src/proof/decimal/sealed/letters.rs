use crate::proof::{decimal, range, width};
use std::num;

fn log(mass: u64) -> u32 {
    use crate::proof::decimal::Figures;
    let near = ((u64::BITS - mass.leading_zeros()) * 1233) >> 12;
    near - u32::from(mass < Figures::TENS[near as usize])
}

/// how many letters a number has, its sign among them
pub(in crate::proof::decimal) fn letters<T: width::Bitwidth>(
    value: T,
) -> range::Fitted<num::NonZeroU8, decimal::Printer<T>> {
    use crate::proof::decimal::{Polarity, parts};
    let (sign, mass) = parts(value);
    let log = if T::MOST <= u64::MAX as u128 {
        log(mass as u64 | 1)
    } else {
        (mass | 1).ilog10()
    };
    let letters = 1 + u64::from(log) + u64::from(sign == Polarity::Subtract);
    // SAFETY: as many letters as this number has, and none has more than `T` allows
    unsafe { range::Fitted::issue(letters) }
}
