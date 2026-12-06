//! Fixed-capacity indexed FIFO lanes.

pub use sealed::{
    tables::{Node, Table},
    value::Value,
};

pub mod entry;
pub mod runtime;

mod sealed;
