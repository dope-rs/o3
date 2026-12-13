use queue::indexed::fifo::Plane;

pub mod arena;
pub mod array;
pub mod capacity;
pub mod heap;
pub mod index;
pub mod map;
pub mod queue;

pub mod raw;

type Membership<'a, T, P, const N: usize, const Q: usize> =
    map::Entry<Plane<'a, T, P, N, Q, true>, Plane<'a, T, P, N, Q, false>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct Bounds<I = usize, C = usize> {
    pub index: I,
    pub capacity: C,
}

const _: () = assert!(size_of::<Bounds>() == 2 * size_of::<usize>());

/// A closed family of exact ownership and state predicates retained by raw proofs.
pub trait Predicate: raw::Sealed {}

impl<P: raw::Sealed> Predicate for P {}
