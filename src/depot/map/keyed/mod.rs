use std::num::NonZero;

use crate::depot::queue::links::Index;

pub(in crate::depot::map::keyed) use sealed::Sealed;
pub use sealed::{
    buckets::{
        Buckets, Preview, Record,
        entries::{Dispatch, Reservation, Split},
        groups::{Group, Grouped, Pair, Track},
    },
    cells::{
        Cells,
        journal::{Append, Full, Journal, JournalPlan, Line, Lines},
        planes::{Halves, PlaneError, PlanePlan, PlaneView, Planes},
    },
    compact::{Compact, Occupied, Vacant},
    dense::Dense,
    fixed::Fixed,
    ranks::{Hashed, Minimum, Node, Ranked},
    rows::{Chain, Grip, Growth},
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

struct Selected<O>(O, Index);

pub trait Cell {
    fn home(&self) -> u64;
}

pub(in crate::depot) trait HasSlot {
    fn slot(&self) -> NonZero<u32>;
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

pub trait Tally: Sealed {
    const NONE: Self;
}

impl Tally for () {
    const NONE: Self = ();
}

impl Tally for u32 {
    const NONE: Self = 0;
}

pub trait Rows<T>: Sealed + AsRef<[T]> {
    fn count(&self) -> usize {
        self.as_ref().len()
    }
}

pub trait Store<T>: Rows<T> + AsMut<[T]> {
    type Limit: Copy;

    fn limit(_: Self::Limit, count: usize) -> u32 {
        (count / 2) as u32
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Uneven;

impl<T> Homes<0> for T {
    fn homes(&self) -> [u64; 0] {
        []
    }
}

impl<T> Rows<T> for Box<[T]> {}

impl<T, const N: usize> Rows<T> for [T; N] {}

impl<T> Rows<T> for &mut [T] {}

impl<T> Rows<T> for &[T] {}

impl<T> Store<T> for Box<[T]> {
    type Limit = u32;

    fn limit(stored: u32, _: usize) -> u32 {
        stored
    }
}

impl<T, const N: usize> Store<T> for [T; N] {
    type Limit = ();
}

impl<T> Store<T> for &mut [T] {
    type Limit = ();
}
