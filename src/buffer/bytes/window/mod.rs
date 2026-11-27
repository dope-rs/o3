//! Mutable byte windows grouped by backing and access pattern.
//! Mechanically checked storage operations for byte windows.

pub(in crate::buffer) use capacity::Capacity;
use plans::try_copy;
pub(in crate::buffer) use plans::try_staged;
pub use snapshot::Snapshot;
pub use copies::{Copies, CopyError};
pub(in crate::buffer) use state::State;

pub mod reserve;

mod capacity;
mod copies;
mod plans;
mod snapshot;
mod state;
