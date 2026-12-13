mod sealed;

pub use sealed::{field::Field, slot::Slot};

pub trait Bound {
    const MAX: usize;
}

pub trait Template {
    const PREFIX: &'static [u8];
    const BEFORE: &'static [u8];
    const AFTER: &'static [u8];
    const SUFFIX: &'static [u8];
    const TRAILER: &'static [u8];
}
