pub(in crate::depot) use block::{QueueBlock, QueueSlot};

use crate::{
    alloc::array,
    depot::queue::{indexed::lanes, links, tagged},
};

mod block;

// SAFETY: the retained Domain fixes disjoint node/endpoint ranges and the inline heads.
// These projections expose only metadata; callers of raw mutation retain membership authority.
unsafe impl<T, C: crate::depot::raw::Count, const N: usize> crate::depot::raw::TagStore
    for array::raw::Block<
        lanes::Value<T>,
        tagged::Domain<[links::raw::Chain; N], C>,
        [links::raw::Chain; N],
    >
{
    type Head = links::raw::Chain;
    type Heads = [links::raw::Chain; N];

    fn heads(&self) -> &Self::Heads {
        self.state()
    }

    unsafe fn hook(&self, index: links::Index) -> &tagged::raw::Hook {
        // SAFETY: this input names an initialized hook in the same fixed backing.
        &unsafe { self.get_unchecked(index.get()) }.hook
    }
}
