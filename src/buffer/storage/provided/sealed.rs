use std::cell;

pub trait Sealed {}
impl Sealed for () {}
impl Sealed for cell::Cell<u32> {}
