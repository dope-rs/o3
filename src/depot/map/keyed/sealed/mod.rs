use crate::depot::array;

pub(in crate::depot::map::keyed) mod buckets;
pub(in crate::depot::map::keyed) mod cells;
pub(in crate::depot::map::keyed) mod compact;
pub(in crate::depot::map::keyed) mod dense;
pub(in crate::depot::map::keyed) mod fixed;
pub(in crate::depot::map::keyed) mod ranks;
pub(in crate::depot::map::keyed) mod rows;
pub(in crate::depot::map::keyed) mod slab;

pub trait Sealed {}

impl Sealed for () {}

impl<const N: usize> Sealed for array::Index<N> {}

impl Sealed for u32 {}

impl Sealed for u64 {}

impl<T> Sealed for Box<[T]> {}

impl<T, const N: usize> Sealed for [T; N] {}

impl<T> Sealed for &mut [T] {}

impl<T> Sealed for &[T] {}
