use crate::alloc::array;

use crate::depot::queue::{
    indexed::{lanes, lanes::runtime},
    links, tagged,
};

// SAFETY: the retained Domain fixes disjoint node/endpoint ranges and the inline heads.
// These projections expose only metadata; callers of raw mutation retain membership authority.
unsafe impl<T, C: crate::depot::raw::Count, const N: usize> crate::depot::raw::TagStore
    for array::raw::Block<lanes::Value<T>, tagged::Domain<[links::raw::Chain; N], C>, [links::raw::Chain; N]>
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

// SAFETY: construction retains the allocation's validated immutable shape and initializes every hook.
unsafe impl<T, C: crate::depot::raw::Count, L: crate::depot::raw::Count, H: tagged::raw::Head>
    crate::depot::raw::TagStore for runtime::Fifo<T, C, L, H>
{
    type Head = H;
    type Heads = [H];
    fn heads(&self) -> &Self::Heads {
        self.block.tail()
    }
    fn is_node(&self, word: u32) -> bool {
        (word as usize) < self.block.extent().shape().capacity().count().get()
    }
    unsafe fn hook(&self, index: links::Index) -> &tagged::raw::Hook {
        &unsafe { self.nodes().get_unchecked(index.get()) }.hook
    }
}

// SAFETY: this owner initializes every hook and publishes values before membership.
unsafe impl<T, C: crate::depot::raw::Count, L: crate::depot::raw::Count, H: tagged::raw::Head>
    crate::depot::raw::LaneStore for runtime::Fifo<T, C, L, H>
{
    type Item = T;
    fn nodes(&self) -> &[lanes::Value<T>] {
        self.block.as_ref()
    }
}

// SAFETY: the initialized lane proof retains this exact owner's live payload.
unsafe impl<'a, T, C: crate::depot::raw::Count, L: crate::depot::raw::Count, H: tagged::raw::Head>
    crate::depot::raw::Project<links::Index, links::raw::Chain> for &'a runtime::Fifo<T, C, L, H>
{
    type Output = &'a T;

    unsafe fn project(self, index: links::Index) -> Self::Output {
        unsafe { (*self.nodes().get_unchecked(index.get()).value.get()).assume_init_ref() }
    }
}

mod store;
pub(in crate::depot) use store::LaneStore;
