use std::cell;

pub trait Pristine {}

impl Pristine for u8 {}
impl Pristine for u16 {}
impl Pristine for u32 {}
impl Pristine for u64 {}
impl Pristine for u128 {}
impl Pristine for usize {}
impl<T: Pristine> Pristine for cell::Cell<T> {}
impl<T: Pristine, const N: usize> Pristine for [T; N] {}
