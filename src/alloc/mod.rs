use std::{cell, mem};

pub use error::Error;
pub use sealed::owned::Global;

use crate::base::num;

pub mod array;
mod error;
pub mod plane;
pub mod raw;
pub(crate) mod sealed;
pub mod tail;

/// The allocator could not satisfy a validated layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exhausted;

/// Capacity or layout arithmetic exceeded a representable bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overflow;

pub trait Blank: Sized {
    const BLANK: Self;
}

impl Blank for () {
    const BLANK: Self = ();
}

impl<W: num::raw::Word> Blank for W {
    const BLANK: Self = W::ZERO;
}

impl Blank for u64 {
    const BLANK: Self = 0;
}

impl<T> Blank for Option<T> {
    const BLANK: Self = None;
}

impl<T> Blank for mem::MaybeUninit<T> {
    const BLANK: Self = Self::uninit();
}

impl<T: Blank> Blank for cell::Cell<T> {
    const BLANK: Self = Self::new(T::BLANK);
}

impl<T: Blank> Blank for cell::UnsafeCell<T> {
    const BLANK: Self = Self::new(T::BLANK);
}

impl<T: Blank, const N: usize> Blank for [T; N] {
    const BLANK: Self = [T::BLANK; N];
}
