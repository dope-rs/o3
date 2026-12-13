mod count;
mod phases;
mod sealed;

pub(in crate::depot) use count::ChainCount;
pub(in crate::depot) use phases::{Numeric, Sealed};
pub use sealed::Proof;
