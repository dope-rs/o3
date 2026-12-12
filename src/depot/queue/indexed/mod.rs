//! Growable payload storage with independent indexed FIFO planes.

use crate::depot::{self, index::Initialized, map};
use fifo::store::Plane;

pub mod exact;
pub mod fifo;
pub mod keyed;
pub mod lanes;
pub mod planes;
pub mod slab;

/// A requested identity outside this queue's allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds<I = usize> {
    pub index: I,
    pub capacity: usize,
}

type Live<S, I, P = ()> = depot::raw::Proof<(S, I), Initialized<P>>;
type Membership<'a, T, P, const N: usize, const Q: usize> =
    map::Entry<Plane<'a, T, P, N, Q, true>, Plane<'a, T, P, N, Q, false>>;
