use std::marker;

use crate::depot::arena::slab::{
    self, entries,
    key::{self, cycle, cycle::Policy},
};

/// One reserved slot of a pinned store awaiting its first value.
pub struct Anchor<
    'a,
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    const RECYCLE: bool = false,
    const N: usize = 1,
    S: slab::Storage = slab::Heap,
> where
    cycle::Mode<RECYCLE>: Policy,
{
    pub(in crate::depot) entry:
        entries::Entry<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S, false, false>,
    tag: marker::PhantomData<fn() -> Tag>,
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, S>
    Anchor<'a, T, Tag, MAX, RECYCLE, N, S>
where
    cycle::Mode<RECYCLE>: Policy,
    S: slab::Storage,
{
    /// # Safety
    /// The original exclusive store loan remains pinned for this lifetime.
    pub(in crate::depot) unsafe fn pinned(
        entry: entries::Entry<'a, T, MAX, entries::Exclusive<RECYCLE>, N, S, false, false>,
    ) -> Self {
        Self {
            entry,
            tag: marker::PhantomData,
        }
    }

    pub fn index(&self) -> u32 {
        self.entry.index().raw()
    }

    pub fn insert(self, value: T) -> key::Handle<Tag, MAX> {
        self.occupy(value).0
    }

    pub fn occupy(
        mut self,
        value: T,
    ) -> (
        key::Handle<Tag, MAX>,
        slab::raw::Anchored<'a, T, Tag, MAX, RECYCLE, N, S>,
    ) {
        self.entry.uninit().write(value);
        let index = self.entry.index();
        let key = key::Handle::new(index.raw(), self.entry.generation());
        // SAFETY: the initialized reservation retains its original pinned owner.
        let entry = unsafe { self.entry.publish(index) };
        (key, unsafe { slab::raw::Anchored::pinned(entry) })
    }
}
