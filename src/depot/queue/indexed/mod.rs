//! Growable payload storage with independent indexed FIFO planes.

pub mod exact;
pub mod fifo;
pub mod keyed;
pub mod lanes;
pub mod planes;
pub mod shared;
pub mod slab;

type Live<S, I, P = ()> = crate::depot::raw::Proof<(S, I), crate::depot::index::Initialized<P>>;
