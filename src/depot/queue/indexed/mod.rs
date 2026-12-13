//! Growable payload storage with independent indexed FIFO planes.

use crate::depot::{self, Membership, index::Initialized};

pub mod exact;
pub mod fifo;
pub mod keyed;
pub mod lanes;
pub mod planes;
pub mod slab;

type Live<S, I, P = ()> = depot::raw::Proof<(S, I), Initialized<P>>;
