use std::mem::MaybeUninit;

use crate::depot::{
    self,
    arena::linked::{
        self,
        fifo::{self, ends::Exclusive},
        head,
    },
};

#[must_use]
pub struct Front<
    'a,
    's,
    T,
    const TRACK: bool,
    E = Exclusive<linked::raw::Index>,
    I = linked::raw::Index,
> {
    store: &'s linked::raw::Store<T>,
    ends: &'a mut E,
    index: I,
}

impl<'s, 'a, T, E, I, const TRACK: bool> Front<'a, 's, T, TRACK, E, I> {
    pub(in crate::depot) unsafe fn new(
        store: &'s linked::raw::Store<T>,
        ends: &'a mut E,
        index: I,
    ) -> Self {
        Self { store, ends, index }
    }
}

impl<'s, 'a, T, E, Tag, const TRACK: bool> Front<'a, 's, T, TRACK, E, linked::raw::Index<Tag>>
where
    for<'b> &'b mut E: depot::raw::EndsPop<linked::raw::Index<Tag>>,
{
    pub fn get(&self) -> &T {
        unsafe { self.store.value(self.index) }
    }

    pub fn get_mut(&mut self) -> &mut T {
        unsafe { &mut *self.store.value_ptr(self.index) }
    }

    fn unlink(
        self,
    ) -> (
        linked::raw::Removed<'s, T, linked::raw::Borrow<'s, T, TRACK>, Tag, true>,
        &'a mut E,
    ) {
        let row = unsafe { linked::raw::Removed::new(self.store, self.index) };
        unsafe { depot::raw::EndsPop::advance(&mut *self.ends, row.next()) };
        (row, self.ends)
    }

    pub(in crate::depot) fn forget_ptr(self) -> *mut T {
        let (row, _) = self.unlink();
        let value = row.value_ptr();
        // SAFETY: the row relinquishes its payload. Release touches only links and counters.
        unsafe { row.empty() }.release();
        value
    }

    pub(in crate::depot) fn move_into<U, const B: u8>(self, place: &mut MaybeUninit<U>)
    where
        T: crate::mem::raw::Convert<U, B>,
    {
        let (row, _) = self.unlink();
        unsafe {
            T::take_into(row.value_ptr(), place);
            row.empty().release();
        }
    }

    pub fn detach(self) -> linked::raw::Live<T, linked::raw::Borrow<'s, T, TRACK>, Tag> {
        self.unlink().0.detach()
    }

    pub fn pop(self) -> T {
        self.unlink().0.pop()
    }

    pub fn discard(self) {
        self.unlink().0.release();
    }
}

impl<'a, T> Front<'a, 'a, T, true, fifo::Fifo> {
    pub(in crate::depot) fn remove(self) -> (T, linked::raw::Vacant<T, linked::raw::Bound<'a, T>>) {
        let (row, ends) = self.unlink();
        unsafe { row.bind(ends) }
    }
}

impl<'s, 'a, T, Tag> Front<'a, 's, T, true, head::List<Tag>, ()> {
    pub fn get(&self) -> &T {
        unsafe { self.store.value(self.ends.first()) }
    }

    fn head(self) -> Front<'a, 's, T, true, head::List<Tag>, linked::raw::Index<Tag>> {
        let Self { store, ends, .. } = self;
        let index = ends.first();
        Front { store, ends, index }
    }

    pub fn pop(self) -> T {
        self.head().pop()
    }

    pub fn take(self) -> (T, linked::raw::Vacant<T, &'s linked::raw::Store<T>, Tag>) {
        self.head().unlink().0.vacate()
    }
}
