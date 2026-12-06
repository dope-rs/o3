mod sealed;

pub(in crate::base::cell) use sealed::Sealed;
pub use sealed::tokens::{Brand, Identity, Token, Value};
