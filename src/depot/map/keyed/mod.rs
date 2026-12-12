pub(in crate::depot::map::keyed) use sealed::Sealed;
pub use sealed::{
    bonded::Bonded,
    cells::Cells,
    chain::{Chain, Grip},
    dense::Dense,
    fixed::Fixed,
    ranks::{Hashed, Minimum, Node, Ranked},
    slab::Slab,
};

pub mod exact;
pub mod inline;
pub mod linked;
pub mod pool;
pub mod raw;
pub mod ring;
mod sealed;
pub mod spool;

pub trait Cell {
    fn home(&self) -> u64;
}

pub trait Probe<T, const I: usize = 0>: Copy {
    fn hash(self) -> u64;
    fn same(self, item: &T) -> Option<&T>;
}

pub trait Key<T>: Probe<T> {
    type Rest;
    fn make(self, rest: Self::Rest) -> T;
}

pub trait Homes<const M: usize> {
    fn homes(&self) -> [u64; M];
}

pub trait Kept: Copy + Sealed {
    fn limit(self, count: usize) -> u32;
}

impl Kept for () {
    fn limit(self, count: usize) -> u32 {
        (count / 2) as u32
    }
}

impl Kept for u32 {
    fn limit(self, _: usize) -> u32 {
        self
    }
}

pub trait Tally: Sealed {
    const NONE: Self;
}

impl Tally for () {
    const NONE: Self = ();
}

impl Tally for u32 {
    const NONE: Self = 0;
}

pub trait Rows<T>: Sealed {
    fn rows(&self) -> &[T];
    fn count(&self) -> usize {
        self.rows().len()
    }
}

pub trait Store<T>: Rows<T> {
    type Limit: Kept;
    fn rows_mut(&mut self) -> &mut [T];
}

#[derive(Debug, PartialEq, Eq)]
pub struct Full;

#[derive(Debug, PartialEq, Eq)]
pub struct Uneven;

impl<T> Homes<0> for T {
    fn homes(&self) -> [u64; 0] {
        []
    }
}

impl<T> Rows<T> for Box<[T]> {
    fn rows(&self) -> &[T] {
        self
    }
}

impl<T, const N: usize> Rows<T> for [T; N] {
    fn rows(&self) -> &[T] {
        self
    }
}

impl<T> Rows<T> for &mut [T] {
    fn rows(&self) -> &[T] {
        self
    }
}

impl<T> Rows<T> for &[T] {
    fn rows(&self) -> &[T] {
        self
    }
}

impl<T> Store<T> for Box<[T]> {
    type Limit = u32;

    fn rows_mut(&mut self) -> &mut [T] {
        self
    }
}

impl<T, const N: usize> Store<T> for [T; N] {
    type Limit = ();

    fn rows_mut(&mut self) -> &mut [T] {
        self
    }
}

impl<T> Store<T> for &mut [T] {
    type Limit = ();

    fn rows_mut(&mut self) -> &mut [T] {
        self
    }
}
