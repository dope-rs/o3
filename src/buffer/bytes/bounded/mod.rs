//! Byte extents representable by a signed 32-bit count.

pub mod raw;

pub use rejected::Rejected;
pub use sealed::{suffix::Suffix, text::Text, value::Value};
pub(in crate::buffer) use source::Source;

/// Largest admitted byte extent.
pub const MAX: usize = i32::MAX as usize;

mod rejected;

mod sealed;

mod source;
