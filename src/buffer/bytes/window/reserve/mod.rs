//! Rings that retain physical space for one fixed-size terminal write.
//! Ring allocation operations.

pub use append::Append;
pub use error::Error;
pub use plan::Plan;
pub use prefix::Prefix;

mod append;
mod error;
mod plan;
mod prefix;
pub mod raw;
