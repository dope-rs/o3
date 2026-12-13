use crate::depot::queue::{indexed::slab, links, tagged};

// SAFETY: Slab retains the initialized metadata allocation and exact N-head domain.
unsafe impl<T, Tag, const MAX: u32, const N: usize, C: crate::depot::raw::Count>
    crate::depot::raw::TagStore for slab::Slab<T, Tag, MAX, tagged::raw::Hook, N, C>
{
    type Head = links::raw::Chain;
    type Heads = [links::raw::Chain; N];
    fn heads(&self) -> &Self::Heads {
        self.block.heads()
    }
    fn is_node(&self, word: u32) -> bool {
        (word as usize) < self.block.capacity()
    }
    unsafe fn hook(&self, index: links::Index) -> &tagged::raw::Hook {
        &unsafe { self.block.metadata.add(index.get()).as_ref() }.hook
    }
}
