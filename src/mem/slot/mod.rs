//! Single-value ownership in exclusively borrowed, uninitialized storage.

use crate::base::cell::region::Identity;
use std::marker::PhantomData;

pub mod raw;
mod sealed;
pub use sealed::{
    batch::{Batch, Running},
    boxed::Boxed,
    entries::{Bare, Child, Occupied, Tagged, Vacant},
    lend::Lend,
    loan::{Borrow, Loan},
    packed::{Pack, Packed, Place},
    phase::{
        First, Join, Product,
        sum::{Arm, Empty, Fork, Leaf, Left, Path, Publish, Reserve, Right, Shape, Space, Sum},
    },
    step::{Resume, Step},
};

type Grant<'p, T, C, B> = PhantomData<(&'p mut T, C, fn(B) -> B)>;

type Halves<'p, 'i, H, B, G, P, R = (H, B)> = (
    Vacant<'p, H, Identity<'i, 0, P>>,
    Vacant<'p, B, Identity<'i, 1, P>>,
    Join<'p, 'i, H, B, G, P, R>,
);

const _: () = {
    assert!(size_of::<Occupied<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Occupied<'_, ()>>>() == size_of::<usize>());
    assert!(size_of::<Vacant<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Vacant<'_, ()>>>() == size_of::<usize>());
    assert!(size_of::<Vacant<'_, (), Identity<'_>>>() == size_of::<usize>());
    assert!(size_of::<Occupied<'_, (), Identity<'_, 1>>>() == size_of::<usize>());
    assert!(size_of::<Join<'_, '_, (), ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Vacant<'_, (), (), Tagged>>>() == size_of::<usize>());
    assert!(size_of::<Option<Occupied<'_, (), (), Tagged>>>() == size_of::<usize>());
    assert!(!std::mem::needs_drop::<Occupied<'_, String, (), Tagged>>());
    assert!(std::mem::needs_drop::<Occupied<'_, String>>());
};
