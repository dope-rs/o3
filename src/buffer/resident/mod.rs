//! Allocation accounting tied to a stable generative lifetime root.

pub(in crate::buffer) use domain::budget::{Admission, Cap};
pub use domain::{
    Domain,
    budget::{BindError, Budget, Charge},
    errors::AllocError,
    reuse::Reuse,
};
pub(in crate::buffer) use shared::state::{Kind, State};
pub use shared::{Shared, exact::Exact};

pub mod bound;
pub mod copy;
pub mod staging;
pub mod write;

mod domain;
mod shared;
