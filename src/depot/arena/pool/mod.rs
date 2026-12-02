use std::marker;

pub mod raw;
pub mod recycle;
pub mod shared;

type Domain<'a, T, C, P, M> =
    marker::PhantomData<fn(&'a recycle::Header<T, C>, P, M) -> &'a recycle::Header<T, C>>;
