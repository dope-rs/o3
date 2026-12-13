use std::marker;

use crate::{base::num, depot};

pub mod bitmap;
mod domain;
mod ordinal;

pub use domain::Domain;
pub use ordinal::Ordinal;

pub mod set;

mod sealed;
pub use sealed::stored::Stored;

/// The retained (owner, key) pair names an initialized slot in that exact owner and plane.
/// Every ownership, lifetime, and state condition of the operation P is retained.
pub struct Initialized<P>(marker::PhantomData<fn(P) -> P>);

/// The retained owner excludes writes to this vacant cell until initialization.
pub struct Vacant<T>(marker::PhantomData<fn(T) -> T>);

/// The retained (owner, key) pair names an initialized slot whose exact owner
/// holds no live borrow of it, so interior admission needs no busy probe.
pub struct Unborrowed<P>(marker::PhantomData<fn(P) -> P>);

/// A native dense ordinal whose maximum representation is the absent sentinel.
pub trait Position:
    num::raw::Word + depot::raw::Link<Item = Self> + Ord + depot::raw::Numeric
{
}

impl Position for u16 {}
impl Position for u32 {}
