mod chain;
mod list;

pub use chain::Chain;
pub use list::List;

#[derive(Debug)]
pub(in crate::depot) enum Insertion {
    First,
    Following,
}
