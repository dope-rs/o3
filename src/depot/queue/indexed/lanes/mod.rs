//! Fixed-capacity indexed FIFO lanes.

pub use sealed::{
    fixed::{Fixed, Member, Vacant},
    tables::{Issuer, Node, Position, Table},
    value::Value,
};

pub mod entry;
pub mod runtime;

mod sealed;
