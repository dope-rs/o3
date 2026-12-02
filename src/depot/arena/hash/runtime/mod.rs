//! Owned resident tables for keys that must outlive an individual borrow.
//! Generational slab handles retain a distinct [`Domain`] for resident hash identities.

pub use domain::Domain;
pub use map::Map;

/// The retained slot is a member of its resident hash index.
pub enum Indexed {}

mod domain;
pub mod entry;
mod map;
