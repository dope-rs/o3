//! Mutable byte windows grouped by backing and access pattern.
//! Mechanically checked storage operations for byte windows.

pub(in crate::buffer) use capacity::Capacity;
pub use cursor::Cursor;
pub use snapshot::Snapshot;

pub mod reserve;

mod capacity;
mod cursor;
mod snapshot;
