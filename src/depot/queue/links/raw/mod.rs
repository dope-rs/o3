mod chain;
mod cycle;
mod list;

use crate::depot::queue::links;
pub use chain::Chain;
pub use cycle::Cycle;
pub use list::List;

#[derive(Debug)]
pub(in crate::depot) enum Insertion {
    First,
    Following,
}

/// Proof that one exact hook is detached from every topology.
pub struct Detached<'a> {
    pub(super) hook: &'a links::Hook,
    pub(super) index: links::Index,
}

impl<'a> Detached<'a> {
    /// # Safety
    /// The exact hook is exclusively detached at this index with no other live capability.
    pub unsafe fn new(hook: &'a links::Hook, index: links::Index) -> Self {
        Self { hook, index }
    }

    pub fn idle(self) {
        self.hook.previous.set(self.index.raw());
        self.hook.next.set(links::Index::END);
    }

    pub fn park(self) {
        self.hook.previous.set(self.index.raw());
        self.hook.next.set(self.index.raw());
    }
}
