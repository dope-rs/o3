pub mod errors;
mod sealed;

pub use sealed::entries::{Occupied, Vacant};
pub use sealed::min::Min;
pub use sealed::plan::Plan;
