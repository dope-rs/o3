use crate::depot::queue::links;

/// Proof that one exact hook is detached from every topology.
pub struct Detached<'a> {
    hook: &'a links::Hook,
    index: links::Index,
}

impl<'a> Detached<'a> {
    /// # Safety
    /// The exact hook is exclusively detached at this index with no other live capability.
    pub unsafe fn new(hook: &'a links::Hook, index: links::Index) -> Self {
        Self { hook, index }
    }

    pub(in crate::depot::queue::links) fn into_parts(self) -> (&'a links::Hook, links::Index) {
        (self.hook, self.index)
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
