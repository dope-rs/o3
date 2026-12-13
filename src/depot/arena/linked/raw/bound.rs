use crate::depot::{
    self,
    arena::linked::{self, fifo},
};
use std::mem;

pub struct Bound<'a, T, Tag = (), const TRACK: bool = true> {
    pub(super) store: &'a linked::raw::Store<T>,
    pub(super) state: &'a mut fifo::Fifo<Tag>,
}

impl<'a, T, Tag, const TRACK: bool> Bound<'a, T, Tag, TRACK> {
    /// # Safety
    /// The state owns this store's live partition under its unchanged TRACK policy.
    pub unsafe fn new(state: &'a mut fifo::Fifo<Tag>, store: &'a linked::raw::Store<T>) -> Self {
        Self { store, state }
    }
}

impl<T, Tag, const TRACK: bool> linked::Sealed<T> for Bound<'_, T, Tag, TRACK> {}

impl<T, Tag, const TRACK: bool> linked::Source<T> for Bound<'_, T, Tag, TRACK> {
    const TRACK: bool = TRACK;

    fn store(&self) -> &linked::raw::Store<T> {
        self.store
    }
}

impl<T, Tag, const TRACK: bool> Bound<'_, T, Tag, TRACK> {
    pub fn pop_front(&mut self) -> Option<T> {
        let index = self.state.links.head()?;
        let front =
            unsafe { depot::raw::Front::<_, TRACK, _, _>::new(self.store, self.state, index) };
        Some(front.pop())
    }
}

impl<'a, T, Tag> Bound<'a, T, Tag> {
    pub fn front_entry(
        self,
    ) -> Option<depot::raw::Front<'a, 'a, T, true, fifo::Fifo<Tag>, linked::raw::Index<Tag>>> {
        let index = self.state.links.head()?;
        Some(unsafe { depot::raw::Front::new(self.store, self.state, index) })
    }
}

const _: () = assert!(
    mem::size_of::<depot::raw::Front<'_, '_, u64, true, fifo::Fifo>>()
        == 3 * mem::size_of::<usize>()
);
