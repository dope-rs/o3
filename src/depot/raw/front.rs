use crate::depot::arena::linked::{self, fifo::ends};

pub struct Front<'a, 's, T, const TRACK: bool> {
    pub(super) ends: &'a mut ends::Exclusive<linked::raw::Index>,
    pub(super) store: &'s linked::raw::Store<T>,
    pub(super) index: linked::raw::Index,
    pub(super) node: &'s linked::raw::Node<T>,
}

impl<'s, T, const TRACK: bool> Front<'_, 's, T, TRACK> {
    pub fn get(&self) -> &T {
        // SAFETY: the exclusive ends keep this exact node live for the loan.
        unsafe { &*self.node.value_ptr() }
    }

    fn unlink(&mut self) {
        // SAFETY: the original head and its successor stay linked until this transition.
        unsafe { self.ends.advance(self.node.next()) };
    }

    pub fn detach(mut self) -> linked::raw::Live<T, linked::raw::Borrow<'s, T, TRACK>> {
        self.unlink();
        unsafe { linked::raw::Live::detached(linked::raw::Borrow(self.store), self.index) }
    }

    pub fn discard(mut self) {
        self.unlink();
        unsafe {
            self.store
                .recycle::<true>(self.index.raw(), self.node, TRACK)
        };
    }
}
