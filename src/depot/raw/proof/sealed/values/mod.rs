use crate::{
    base::num,
    depot::{
        self,
        arena::{linked, slab::external},
        index::Initialized,
        queue::{
            indexed::{exact, fifo},
            links,
        },
    },
};

// SAFETY: the proof retains an exclusive initialized index in this exact slice.
unsafe impl<'a, T> depot::raw::Project<usize> for &'a mut [T] {
    type Output = &'a mut T;

    fn project(live: depot::raw::Proof<(Self, usize), Initialized<()>>) -> Self::Output {
        let (slice, index) = live.into_inner();
        unsafe { slice.get_unchecked_mut(index) }
    }
}

unsafe impl<'a, T: Copy + Eq, I: depot::raw::Compact> depot::raw::Project<I>
    for &'a mut fifo::List<T, I>
{
    type Output = exact::Entry<'a, T, I>;

    fn project(live: depot::raw::Proof<(Self, I), Initialized<()>>) -> Self::Output {
        let (owner, index) = live.into_inner();
        exact::Entry::from_source(super::pack(((owner, ()), index))).0
    }
}

// SAFETY: Key preserves each emitted identity and its exact index.
unsafe impl<K: crate::depot::raw::Key> crate::depot::raw::Address for K {
    fn index(self) -> usize {
        crate::depot::raw::Key::index(self)
    }
}

// SAFETY: `None` is absent; `Some` round-trips every item exactly.
unsafe impl<I: Copy + Eq> crate::depot::raw::Link for Option<I> {
    type Item = I;

    const NONE: Self = None;

    fn item(self) -> Option<I> {
        self
    }

    fn some(item: I) -> Self {
        Some(item)
    }
}

trait Sentinel: Copy + Eq {
    const ABSENT: Self;
}

impl Sentinel for u16 {
    const ABSENT: Self = Self::MAX;
}

impl Sentinel for u32 {
    const ABSENT: Self = Self::MAX;
}

impl<Tag> Sentinel for linked::raw::Index<Tag> {
    const ABSENT: Self = Self::NONE;
}

// SAFETY: the maximum primitive value is the reserved sentinel.
unsafe impl<I: Sentinel> depot::raw::Link for I {
    type Item = Self;

    const NONE: Self = Self::ABSENT;

    fn item(self) -> Option<Self> {
        (self != Self::NONE).then_some(self)
    }

    fn some(item: Self) -> Self {
        item
    }
}

mod key;

// SAFETY: every u32 is its own complete compact identity; both conversions
// return their scalar input without callbacks, panics, or reentry.
unsafe impl crate::depot::raw::Compact for u32 {
    const MAX: u32 = u32::MAX;

    fn into_raw(self) -> u32 {
        self
    }

    unsafe fn from_raw(raw: u32) -> Self {
        raw
    }
}

mod exacts;

// SAFETY: copies retain the complete logical identity and its numeric index.
unsafe impl<G: num::Step, Tag> crate::depot::raw::Address for external::Key<G, Tag> {
    fn index(self) -> usize {
        self.index() as usize
    }
}

// SAFETY: copies retain one complete compact identity and its total numeric index.
unsafe impl crate::depot::raw::Address for links::Index {
    fn index(self) -> usize {
        self.get()
    }
}
