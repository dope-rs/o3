mod chain;
mod cycle;
mod list;

pub use chain::Chain;
pub use cycle::Cycle;
pub use list::List;

#[derive(Debug)]
pub(in crate::depot) enum Insertion {
    First,
    Following,
}
