//! Indexed FIFO lanes whose count is chosen at runtime.

pub use sealed::fifo::Fifo;

mod capacity;
mod sealed;
