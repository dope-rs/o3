//! Fixed direct-address maps.

mod error;
pub mod raw;
mod sealed;

pub use error::Error;
pub use sealed::{occupied::Occupied, table::Table};
