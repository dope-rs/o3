use crate::depot::queue::links;

/// Slot metadata policy retaining initialized membership and exact chain/head layout.
/// The linked predicate precisely identifies initialized payloads; free successors preserve the admitted index domain.
pub trait IndexedHook {
    type Head: Default;
    type Chain: Default;
    fn new(index: links::Index, next: Option<links::Index>) -> Self
    where
        Self: Sized,
    {
        Self::from_hook(links::Hook::vacant(index, next))
    }
    fn from_hook(hook: links::Hook) -> Self;
    fn is_linked(&self, index: links::Index) -> bool;
    fn next(&self) -> u32;
}

impl IndexedHook for links::Hook {
    type Head = links::raw::Chain<()>;
    type Chain = links::raw::Chain<()>;
    fn from_hook(hook: links::Hook) -> Self {
        hook
    }
    fn is_linked(&self, index: links::Index) -> bool {
        self.previous.get() != index.raw()
    }
    fn next(&self) -> u32 {
        self.next.get()
    }
}
