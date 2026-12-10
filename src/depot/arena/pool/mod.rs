use std::marker;

pub mod raw;
pub mod recycle;
pub mod shared;

type Domain<'a, T, P> =
    marker::PhantomData<fn(&'a recycle::Header<T>, P) -> &'a recycle::Header<T>>;
