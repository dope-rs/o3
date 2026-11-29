mod hole;
mod queue;
mod source;

pub(in crate::depot) use hole::Hole;
pub use hole::{append, remove, replace};
pub use queue::{Entry, Min};
pub use source::Source;
