mod sealed;

pub(in crate::buffer::segments) use sealed::Clip;
pub use sealed::owners::{Header, Iter, Owned};
