//! Generation-aware resident values indexed by the fixed hash directory.
//! Values stay stable while compact positions form the directory.

pub use plan::Plan;
pub use vacant::Vacant;

pub mod errors;
pub mod runtime;

mod plan;
pub mod raw;
mod vacant;
