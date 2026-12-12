use std::marker;

mod sealed;

pub(in crate::base::cell) use sealed::Sealed;
pub use sealed::tokens::{Brand, Identity, Seed, Token, Value};

pub trait Ordinal {
    const AT: usize;
}

impl Ordinal for () {
    const AT: usize = 0;
}

impl<N: Ordinal> Ordinal for (N,) {
    const AT: usize = N::AT + 1;
}

#[derive(Debug)]
pub struct Rank<const ID: u8, P>(marker::PhantomData<P>);

const _: () = assert!(size_of::<Rank<1, ()>>() == 0);
