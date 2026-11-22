use slab::phase;

use crate::depot::queue::{indexed::slab, links, tagged};

// SAFETY: Slab retains the initialized metadata allocation and exact N-head domain.
unsafe impl<T, Tag, const MAX: u32, const N: usize, C: crate::depot::raw::Count>
    crate::depot::raw::TagStore for slab::Slab<T, Tag, MAX, tagged::Hook, N, C>
{
    type Head = links::Chain;
    type Heads = [links::Chain; N];
    fn heads(&self) -> &Self::Heads {
        self.block.heads()
    }
    fn is_node(&self, word: u32) -> bool {
        (word as usize) < self.block.capacity()
    }
    unsafe fn hook(&self, index: links::Index) -> &tagged::Hook {
        &unsafe { self.block.metadata.add(index.get()).as_ref() }.hook
    }
}

// SAFETY: the live proof transfers the original exclusive owner and initialized slot unchanged.
unsafe impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
> crate::depot::raw::Project<links::Index, H> for &'a mut slab::Slab<T, Tag, MAX, H, N, C>
{
    type Output = slab::Slot<'a, T, Tag, MAX, H, N, C>;

    unsafe fn project(self, index: links::Index) -> Self::Output {
        slab::Slot {
            core: self,
            index,
            phase: phase::Occupied,
        }
    }
}

// SAFETY: the initialized payload retains the complete source borrow's lifetime.
unsafe impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: crate::depot::raw::IndexedHook,
    const N: usize,
    C: crate::depot::raw::Count,
> crate::depot::raw::Project<links::Index, H> for &'a slab::Slab<T, Tag, MAX, H, N, C>
{
    type Output = &'a T;

    unsafe fn project(self, index: links::Index) -> Self::Output {
        unsafe { self.block.pair(index) }.1
    }
}

// SAFETY: this private phase retains initialized payload and metadata under the exclusive allocation borrow.
unsafe impl<T, Tag, const MAX: u32, const N: usize, C: crate::depot::raw::Count>
    crate::depot::raw::TagEntry
    for slab::Slot<'_, T, Tag, MAX, tagged::Hook, N, C, phase::Metadata>
{
    type Store = slab::Slab<T, Tag, MAX, tagged::Hook, N, C>;
    fn store(&self) -> &Self::Store {
        self.core
    }
    fn index(&self) -> links::Index {
        self.index
    }
    fn hook(&self) -> &tagged::Hook {
        &unsafe { self.core.block.metadata.add(self.index.get()).as_ref() }.hook
    }
}
