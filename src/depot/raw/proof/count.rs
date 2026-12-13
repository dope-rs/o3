use std::cell::Cell;

/// Optional cardinality storage for an indexed chain.
pub trait ChainCount: Copy {
    const EMPTY: Self;
    fn storage(count: &Cell<Self>) -> Option<&Cell<u32>>;
}

impl ChainCount for u32 {
    const EMPTY: Self = 0;

    fn storage(count: &Cell<Self>) -> Option<&Cell<u32>> {
        Some(count)
    }
}

impl ChainCount for () {
    const EMPTY: Self = ();

    fn storage(_: &Cell<Self>) -> Option<&Cell<u32>> {
        None
    }
}
